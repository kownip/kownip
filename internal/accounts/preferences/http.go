package preferences

import (
	"bytes"
	"encoding/json"
	"errors"
	"log/slog"
	"net/http"
	"regexp"
	"strconv"
	"time"

	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/identity"
)

// Keys moss accepts. A new preference is a new entry here, with the largest
// document it may hold.
const (
	// KeySubtitleStyle is how the person wants subtitles drawn (KOW request 19).
	KeySubtitleStyle = "subtitle-style"
	// KeyAudioLanguage and KeySubtitleLanguage are the languages playback
	// picks first, as {"version": 1, "language": "<ISO 639-1 or 639-2>"}, so
	// the choice follows the person to every device.
	KeyAudioLanguage    = "audio-language"
	KeySubtitleLanguage = "subtitle-language"
	// KeyAppearance is how the client looks for this person: the colour scheme
	// today ({"version": 1, "scheme": "ocean"}), poster size and density later,
	// in the same document (KOW request 20). moss does not read inside it.
	KeyAppearance = "appearance"
	// KeyPlayback is the playback document (KOW request 12, user side):
	// {"version": 1, "audio": {"language": "ja"}, "subtitles": {"mode": "foreign_only",
	// "language": "en"}, "autoplay_next_episode": true}. moss reads only audio.language,
	// subtitles.mode and subtitles.language when it picks tracks; autoplay_next_episode
	// and any other field are for clients. The rest of the document is opaque.
	KeyPlayback = "playback"
)

// maxBytes is the largest document accepted per key. A key not listed is
// unknown and answers 404.
var maxBytes = map[string]int{
	KeySubtitleStyle:    8 << 10,
	KeyAudioLanguage:    64,
	KeySubtitleLanguage: 64,
	KeyAppearance:       2 << 10,
	KeyPlayback:         8 << 10,
}

// Setting is one user setting in the registry: a preference with the name,
// label and description the settings screens and the in-app search show
// (search decision Q2, task 13.P3).
type Setting struct {
	Name        string // user.settings.<page>.<name>; also accepted as the preference key
	Key         string // the preference key
	Label       string
	Description string
	Page        string // the client settings page that edits it
}

// Registry lists every user setting. A new user setting is a new preference
// key above plus an entry here.
var Registry = []Setting{
	{Name: "user.settings.subtitles.style", Key: KeySubtitleStyle, Label: "Subtitle style", Page: "subtitles",
		Description: "How subtitles look: font, size, colour, outline and background."},
	{Name: "user.settings.playback.audio_language", Key: KeyAudioLanguage, Label: "Default audio language", Page: "playback",
		Description: "The audio track language playback picks first."},
	{Name: "user.settings.playback.subtitle_language", Key: KeySubtitleLanguage, Label: "Default subtitle language", Page: "playback",
		Description: "The subtitle language playback picks first, or none."},
	{Name: "user.settings.playback.autoplay_next_episode", Key: KeyPlayback, Label: "Play next episode automatically", Page: "playback",
		Description: "The player starts the next episode when one ends."},
	{Name: "user.settings.appearance.scheme", Key: KeyAppearance, Label: "Appearance", Page: "appearance",
		Description: "The colour scheme and how the app looks, on every device."},
}

// Resolve maps a registry name to its preference key; other keys pass through.
func Resolve(key string) string {
	for _, s := range Registry {
		if s.Name == key {
			return s.Key
		}
	}
	return key
}

// Handler serves the signed-in user's own preferences.
type Handler struct {
	store *Store
	log   *slog.Logger
}

// New builds a preferences handler. log may be nil, which suppresses logging.
func New(store *Store, log *slog.Logger) *Handler {
	return &Handler{store: store, log: log}
}

// Routes registers the preference endpoints on r.
func (h *Handler) Routes(r api.Router) {
	r.Handle("GET /api/v1/me/preferences/{key}", api.Handle(h.get, h.log))
	r.Handle("PUT /api/v1/me/preferences/{key}", api.Handle(h.put, h.log))
	r.Handle("DELETE /api/v1/me/preferences/{key}", api.Handle(h.delete, h.log))
	r.Handle("GET /api/v1/me/settings", api.Handle(h.listSettings, h.log))
}

type putBody struct {
	Value json.RawMessage `json:"value"`
}

type preferenceResponse struct {
	Key       string          `json:"key"`
	Value     json.RawMessage `json:"value"`
	UpdatedAt time.Time       `json:"updated_at"`
}

var itemSubtitleKey = regexp.MustCompile(`^item-subtitle-[A-Za-z0-9_-]{1,128}$`)
var seriesPlaybackKey = regexp.MustCompile(`^series-playback-[A-Za-z0-9_-]{1,128}$`)

// known returns the size limit for key, or answers 404 unknown_preference.
func known(key string) (int, error) {
	key = Resolve(key)
	if itemSubtitleKey.MatchString(key) || seriesPlaybackKey.MatchString(key) {
		return 256, nil
	}
	limit, ok := maxBytes[key]
	if !ok {
		return 0, api.Errorf(http.StatusNotFound, "unknown_preference", "no preference named %q", key)
	}
	return limit, nil
}

// Check answers the error a PUT of value under key would get, or nil. The mock
// server uses it so it refuses exactly what moss refuses.
func Check(key string, value json.RawMessage) error {
	limit, err := known(key)
	if err != nil {
		return err
	}
	return validate(value, limit)
}

// validate checks a document: within the size limit, a JSON object, with a
// whole-number `version` of at least 1. Nothing else inside is read.
func validate(value json.RawMessage, limit int) error {
	if len(value) == 0 {
		return api.BadRequest("invalid_preference", "value is required")
	}
	if len(value) > limit {
		return api.BadRequest("invalid_preference", "value exceeds %d bytes", limit)
	}
	var doc struct {
		Version json.RawMessage `json:"version"`
	}
	dec := json.NewDecoder(bytes.NewReader(value))
	if err := dec.Decode(&doc); err != nil {
		return api.BadRequest("invalid_preference", "value must be a JSON object")
	}
	// The raw text, so "1" (a string) and 1.5 are refused as well as 0.
	if version, err := strconv.ParseInt(string(doc.Version), 10, 64); err != nil || version < 1 {
		return api.BadRequest("invalid_preference", "value must have a whole-number version of at least 1")
	}
	return nil
}

func (h *Handler) user(r *http.Request) (string, error) {
	u, ok := identity.UserFrom(r.Context())
	if !ok {
		return "", api.Errorf(http.StatusUnauthorized, "unauthenticated", "sign in required")
	}
	return u.ID, nil
}

func (h *Handler) get(w http.ResponseWriter, r *http.Request) error {
	key := Resolve(r.PathValue("key"))
	if _, err := known(key); err != nil {
		return err
	}
	userID, err := h.user(r)
	if err != nil {
		return err
	}
	e, err := h.store.Get(r.Context(), userID, key)
	if errors.Is(err, ErrNotFound) {
		return api.Errorf(http.StatusNotFound, "no_preference", "nothing stored for %q", key)
	}
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, preferenceResponse{Key: key, Value: e.Value, UpdatedAt: e.UpdatedAt})
	return nil
}

func (h *Handler) put(w http.ResponseWriter, r *http.Request) error {
	key := Resolve(r.PathValue("key"))
	limit, err := known(key)
	if err != nil {
		return err
	}
	userID, err := h.user(r)
	if err != nil {
		return err
	}
	var body putBody
	if err := api.DecodeJSON(w, r, &body); err != nil {
		return err
	}
	if err := validate(body.Value, limit); err != nil {
		return err
	}
	// Stored compacted, so the same document always reads back the same.
	var compact bytes.Buffer
	if err := json.Compact(&compact, body.Value); err != nil {
		return api.BadRequest("invalid_preference", "value must be a JSON object")
	}
	if err := h.store.Put(r.Context(), userID, key, compact.Bytes()); err != nil {
		return err
	}
	e, err := h.store.Get(r.Context(), userID, key)
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, preferenceResponse{Key: key, Value: e.Value, UpdatedAt: e.UpdatedAt})
	return nil
}

func (h *Handler) delete(w http.ResponseWriter, r *http.Request) error {
	key := Resolve(r.PathValue("key"))
	if _, err := known(key); err != nil {
		return err
	}
	userID, err := h.user(r)
	if err != nil {
		return err
	}
	if err := h.store.Delete(r.Context(), userID, key); err != nil {
		return err
	}
	w.WriteHeader(http.StatusNoContent)
	return nil
}

type settingJSON struct {
	Name        string `json:"name"`
	Key         string `json:"key"`
	Label       string `json:"label"`
	Description string `json:"description"`
	Page        string `json:"page"`
	Set         bool   `json:"set"`
}

// listSettings lists the user settings registry and which of them the
// signed-in user has stored. Values are read with getPreference.
func (h *Handler) listSettings(w http.ResponseWriter, r *http.Request) error {
	userID, err := h.user(r)
	if err != nil {
		return err
	}
	items := make([]settingJSON, 0, len(Registry))
	for _, s := range Registry {
		_, err := h.store.Get(r.Context(), userID, s.Key)
		set := err == nil
		if err != nil && !errors.Is(err, ErrNotFound) {
			return err
		}
		items = append(items, settingJSON{Name: s.Name, Key: s.Key, Label: s.Label, Description: s.Description, Page: s.Page, Set: set})
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items})
	return nil
}
