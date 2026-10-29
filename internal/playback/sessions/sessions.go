// Package sessions is the in-memory registry of open playback sessions: who is
// watching what, and whether the stream is still being fetched. A session has
// no stop call. It is idle after a gap with no request, not listed after a
// longer gap (dropped), and removed when its signed link expires. The delivered
// bitrate is the bytes served over the last rateWindow.
//
// Every method takes the current time, so the rules can be tested without a
// clock. The registry is lost on restart, like the activity ring.
package sessions

import (
	"crypto/rand"
	"encoding/hex"
	"fmt"
	"sort"
	"sync"
	"time"
)

// rateWindow is how far back the delivered bitrate looks.
const rateWindow = 10 * time.Second

// Item is the media a session plays. Season, Episode and Year are 0 when they
// do not apply or are unknown.
type Item struct {
	ID          string
	Kind        string // "movie" or "episode"
	Title       string
	SeriesTitle string
	Season      int
	Episode     int
	Year        int
}

// User is the account a session belongs to.
type User struct {
	ID   string
	Name string
}

// Session is one open playback session.
type Session struct {
	ID     string
	User   User
	Item   Item
	FileID string
	// Mode is "remux" or "transcode"; TranscodeReason is set for transcodes.
	Mode            string
	TranscodeReason string
	// Protocol is "hls" or "dash"; Packager is "mpegts", "fmp4" or "webm".
	Protocol string
	Packager string
	// DurationMS is the item's duration, 0 when unknown.
	DurationMS int64
	// Video, Audio and Output are nil when unknown. Output is set for
	// transcodes only.
	Video      *Video
	Audio      *Audio
	Output     *Output
	ClientName string
	StartedAt  time.Time
	// ExpiresAt is the expiry of the signed link the session was issued with.
	ExpiresAt  time.Time
	LastSeenAt time.Time
	// Bytes is the media bytes served to the session so far.
	Bytes uint64
	// window holds the bytes served per second, newest last, for the bitrate.
	window []byteSample
}

// Video is the source video stream. Zero fields are unknown.
type Video struct {
	Codec  string
	Width  int
	Height int
}

// Audio is the chosen audio stream. Zero fields are unknown.
type Audio struct {
	Codec    string
	Channels int
	Language string
}

// Output is what a transcode produces. Zero fields are unknown.
type Output struct {
	VideoCodec string
	MaxHeight  int
	BitrateBPS int64
}

// byteSample is the bytes served during one second, which starts at at.
type byteSample struct {
	at    time.Time
	bytes uint64
}

// View is a listed session at one instant. Idle is true once no request has
// arrived for the idle gap. BitrateBPS is the delivered rate over the last
// rateWindow; it is nil while the session is idle.
type View struct {
	Session
	Idle       bool
	BitrateBPS *int64
}

// Registry holds the sessions. It is safe for concurrent use.
type Registry struct {
	idle time.Duration
	drop time.Duration

	mu       sync.Mutex
	sessions map[string]*Session
}

// New builds a registry. A session is idle after idle without a request and
// is not listed after drop without one. Both must be positive.
func New(idle, drop time.Duration) *Registry {
	return &Registry{idle: idle, drop: drop, sessions: map[string]*Session{}}
}

// Start opens a session at now and returns its id. The caller sets every field
// but the id and the times; LastSeenAt and StartedAt are set here.
func (r *Registry) Start(s Session, now time.Time) (string, error) {
	var raw [16]byte
	if _, err := rand.Read(raw[:]); err != nil {
		return "", fmt.Errorf("sessions: id: %w", err)
	}
	s.ID = hex.EncodeToString(raw[:])
	s.StartedAt = now
	s.LastSeenAt = now

	r.mu.Lock()
	defer r.mu.Unlock()
	r.sweep(now)
	r.sessions[s.ID] = &s
	return s.ID, nil
}

// Touch records a request for the session at now. It reports false when the
// session is unknown or its link has expired. A session that was dropped for
// lack of requests is listed again by its next request, as long as the link
// is still valid.
func (r *Registry) Touch(id string, now time.Time) bool {
	r.mu.Lock()
	defer r.mu.Unlock()
	s, ok := r.sessions[id]
	if !ok || !now.Before(s.ExpiresAt) {
		return false
	}
	s.LastSeenAt = now
	return true
}

// AddBytes adds n bytes served at now to the session. An unknown id is ignored.
// Bytes are kept per second and the samples outside the rate window are
// dropped, so the memory per session stays bounded.
func (r *Registry) AddBytes(id string, n uint64, now time.Time) {
	r.mu.Lock()
	defer r.mu.Unlock()
	s, ok := r.sessions[id]
	if !ok {
		return
	}
	s.Bytes += n
	sec := now.Truncate(time.Second)
	if k := len(s.window); k > 0 && s.window[k-1].at.Equal(sec) {
		s.window[k-1].bytes += n
	} else {
		s.window = append(s.window, byteSample{at: sec, bytes: n})
	}
	for len(s.window) > 0 && now.Sub(s.window[0].at) >= rateWindow {
		s.window = s.window[1:]
	}
}

// Snapshot returns the listed sessions at now, newest first.
func (r *Registry) Snapshot(now time.Time) []View {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.sweep(now)
	out := []View{}
	for _, s := range r.sessions {
		if r.dropped(s, now) {
			continue
		}
		v := View{Session: *s, Idle: now.Sub(s.LastSeenAt) >= r.idle}
		// The window is internal; a listed copy must not share it.
		v.window = nil
		if !v.Idle {
			bps := rate(s.window, now)
			v.BitrateBPS = &bps
		}
		out = append(out, v)
	}
	sort.Slice(out, func(i, j int) bool {
		if !out[i].StartedAt.Equal(out[j].StartedAt) {
			return out[i].StartedAt.After(out[j].StartedAt)
		}
		return out[i].ID < out[j].ID
	})
	return out
}

// Counts returns how many sessions are listed at now and how many of them
// transcode.
func (r *Registry) Counts(now time.Time) (active, transcodes int) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.sweep(now)
	for _, s := range r.sessions {
		if r.dropped(s, now) {
			continue
		}
		active++
		if s.Mode == "transcode" {
			transcodes++
		}
	}
	return active, transcodes
}

// rate is the bits per second delivered over the rate window ending at now.
func rate(window []byteSample, now time.Time) int64 {
	var bytes uint64
	for _, b := range window {
		if now.Sub(b.at) < rateWindow {
			bytes += b.bytes
		}
	}
	return int64(float64(bytes) * 8 / rateWindow.Seconds())
}

// dropped reports whether the session has gone quiet for the drop gap. Callers
// hold r.mu.
func (r *Registry) dropped(s *Session, now time.Time) bool {
	return now.Sub(s.LastSeenAt) >= r.drop
}

// sweep removes sessions whose link has expired. Callers hold r.mu.
func (r *Registry) sweep(now time.Time) {
	for id, s := range r.sessions {
		if !now.Before(s.ExpiresAt) {
			delete(r.sessions, id)
		}
	}
}
