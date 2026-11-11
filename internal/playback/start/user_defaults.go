package start

import (
	"context"
	"encoding/json"
	"errors"
	"strings"

	userprefs "github.com/kownip/moss/internal/accounts/preferences"
	"github.com/kownip/moss/internal/platform/identity"
	"github.com/kownip/moss/internal/playback/selection"
	"github.com/kownip/moss/internal/vodengine"
)

// UserPreferences reads one stored preference document of a user. ok is false
// when nothing is stored under key.
type UserPreferences interface {
	Get(ctx context.Context, userID, key string) (value []byte, ok bool, err error)
}

// StoredPreferences adapts the per-user preference store to UserPreferences.
func StoredPreferences(store *userprefs.Store) UserPreferences {
	return storedPreferences{store: store}
}

type storedPreferences struct {
	store *userprefs.Store
}

func (s storedPreferences) Get(ctx context.Context, userID, key string) ([]byte, bool, error) {
	e, err := s.store.Get(ctx, userID, key)
	if errors.Is(err, userprefs.ErrNotFound) {
		return nil, false, nil
	}
	if err != nil {
		return nil, false, err
	}
	return e.Value, true, nil
}

// maxLanguageLen is the longest language name taken from a stored document.
const maxLanguageLen = 32

// originalLanguage is the stored language that means the file's own language:
// the language of its default audio track.
const originalLanguage = "original"

// playbackDocument is the part of the user's playback document moss reads.
// Every other field belongs to the clients.
type playbackDocument struct {
	Version *int `json:"version"`
	Audio   *struct {
		Language *string `json:"language"`
	} `json:"audio"`
	Subtitles *struct {
		Mode     *string `json:"mode"`
		Language *string `json:"language"`
	} `json:"subtitles"`
}

// languageDocument is the shape of the audio-language and subtitle-language
// keys: {"version": 1, "language": "<code>"}.
type languageDocument struct {
	Version  *int    `json:"version"`
	Language *string `json:"language"`
}

// userChoices are the track choices one person saved. An empty field is not
// set, so the server default applies.
type userChoices struct {
	audioLanguage    string
	subtitleMode     string
	subtitleLanguage string
}

// userChoices reads the signed-in user's saved choices. The playback document
// wins field by field; the audio-language and subtitle-language keys fill in
// the languages it leaves out. A document that cannot be read or is malformed
// is ignored, so it never fails a playback. With no signed-in user, or no
// store, there are no choices.
func (h *Handler) userChoices(ctx context.Context) userChoices {
	var c userChoices
	if h.prefs == nil {
		return c
	}
	user, ok := identity.UserFrom(ctx)
	if !ok {
		return c
	}

	var doc playbackDocument
	if h.readPreference(ctx, user.ID, userprefs.KeyPlayback, &doc) {
		if err := doc.check(); err != nil {
			h.ignorePreference(userprefs.KeyPlayback, err)
		} else {
			c = doc.choices()
		}
	}
	if c.audioLanguage == "" {
		c.audioLanguage = h.languagePreference(ctx, user.ID, userprefs.KeyAudioLanguage)
	}
	if c.subtitleLanguage == "" {
		c.subtitleLanguage = h.languagePreference(ctx, user.ID, userprefs.KeySubtitleLanguage)
	}
	return c
}

// seriesChoices overrides only the languages explicitly set for this series.
// A subtitle language opts in to subtitles; an explicit playback request still wins.
func (h *Handler) seriesChoices(ctx context.Context, seriesID string) userChoices {
	var c userChoices
	if h.prefs == nil || seriesID == "" {
		return c
	}
	user, ok := identity.UserFrom(ctx)
	if !ok {
		return c
	}
	var doc struct {
		Version          *int    `json:"version"`
		AudioLanguage    *string `json:"audioLanguage"`
		SubtitleLanguage *string `json:"subtitleLanguage"`
	}
	key := "series-playback-" + seriesID
	if !h.readPreference(ctx, user.ID, key, &doc) {
		return c
	}
	if doc.Version == nil || *doc.Version != 1 {
		return c
	}
	if doc.AudioLanguage != nil && validLanguage(*doc.AudioLanguage) {
		c.audioLanguage = *doc.AudioLanguage
	}
	if doc.SubtitleLanguage != nil && validLanguage(*doc.SubtitleLanguage) {
		c.subtitleLanguage = *doc.SubtitleLanguage
		c.subtitleMode = "always"
	}
	return c
}

// overlay returns d with the saved choices in place of the server defaults.
// "original" resolves to the language of info's default audio track, or to no
// language when the file has none.
func (c userChoices) overlay(d selection.Defaults, info *vodengine.MediaInfo) selection.Defaults {
	if c.audioLanguage != "" {
		d.AudioLanguage = resolveOriginal(c.audioLanguage, info)
	}
	if c.subtitleMode != "" {
		d.SubtitleMode = c.subtitleMode
	}
	if c.subtitleLanguage != "" {
		d.SubtitleLanguage = resolveOriginal(c.subtitleLanguage, info)
	}
	return d
}

func resolveOriginal(lang string, info *vodengine.MediaInfo) string {
	if lang != originalLanguage {
		return lang
	}
	for i := range info.Tracks {
		t := &info.Tracks[i]
		if t.Type == vodengine.TrackAudio && t.Default && t.Language != "" {
			return t.Language
		}
	}
	return "none"
}

// check reports why a playback document cannot be used, or nil. Its version
// must be at least 1, and each field moss reads must have a valid value.
func (d playbackDocument) check() error {
	if d.Version == nil || *d.Version < 1 {
		return errors.New("version must be a whole number of at least 1")
	}
	if d.Audio != nil && d.Audio.Language != nil && !validLanguage(*d.Audio.Language) {
		return errors.New("audio.language is not a language")
	}
	if d.Subtitles != nil {
		if d.Subtitles.Mode != nil {
			switch *d.Subtitles.Mode {
			case "off", "foreign_only", "always":
			default:
				return errors.New("subtitles.mode is not off, foreign_only or always")
			}
		}
		if d.Subtitles.Language != nil && !validLanguage(*d.Subtitles.Language) {
			return errors.New("subtitles.language is not a language")
		}
	}
	return nil
}

// choices returns the fields of a checked document. check must have passed.
func (d playbackDocument) choices() userChoices {
	var c userChoices
	if d.Audio != nil && d.Audio.Language != nil {
		c.audioLanguage = *d.Audio.Language
	}
	if d.Subtitles != nil {
		if d.Subtitles.Mode != nil {
			c.subtitleMode = *d.Subtitles.Mode
		}
		if d.Subtitles.Language != nil {
			c.subtitleLanguage = *d.Subtitles.Language
		}
	}
	return c
}

// languagePreference returns the language of a legacy language key, or "" when
// it is absent or unusable.
func (h *Handler) languagePreference(ctx context.Context, userID, key string) string {
	var doc languageDocument
	if !h.readPreference(ctx, userID, key, &doc) {
		return ""
	}
	if doc.Version == nil || *doc.Version < 1 || doc.Language == nil || !validLanguage(*doc.Language) {
		h.ignorePreference(key, errors.New("not a version and language document"))
		return ""
	}
	return *doc.Language
}

// readPreference decodes the stored document under key into v. It reports
// false when nothing is stored, or when the document cannot be read or decoded.
func (h *Handler) readPreference(ctx context.Context, userID, key string, v any) bool {
	raw, ok, err := h.prefs.Get(ctx, userID, key)
	if err != nil {
		h.ignorePreference(key, err)
		return false
	}
	if !ok {
		return false
	}
	// The error text is not logged: it can quote part of the stored document.
	if err := json.Unmarshal(raw, v); err != nil {
		h.ignorePreference(key, errors.New("malformed document"))
		return false
	}
	return true
}

// ignorePreference logs a stored document that playback does not use.
func (h *Handler) ignorePreference(key string, err error) {
	if h.log != nil {
		h.log.Warn("playback: ignoring stored preference", "key", key, "error", err)
	}
}

func validLanguage(lang string) bool {
	trimmed := strings.TrimSpace(lang)
	return trimmed != "" && len(trimmed) <= maxLanguageLen
}
