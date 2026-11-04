package selection

import (
	"sync/atomic"
)

// Defaults are the server-wide track choices that apply when a request leaves
// them open. The zero value is the built-in behaviour: no language preference,
// the container's default audio track, subtitles off.
type Defaults struct {
	// AudioLanguage is the audio language to prefer when the request names
	// none. "" and "none" mean no preference.
	AudioLanguage string
	// AudioNoDefaultTrack skips the container's default audio track when no
	// preferred language matches, and takes the first track instead.
	AudioNoDefaultTrack bool
	// SubtitleLanguage is the subtitle language used when the request names
	// none. "" and "none" mean no language.
	SubtitleLanguage string
	// SubtitleMode is off, forced_only, foreign_only or always, applied when the
	// request leaves subtitle_mode out. "" means off. foreign_only shows subtitles
	// only when the chosen audio is not in SubtitleLanguage.
	SubtitleMode string
}

// apply fills in the open parts of prefs from d. A request's own choice always
// wins: an omitted subtitle_mode takes the default mode, and a default language
// is used only when the request gave no languages for the same field.
func (d Defaults) apply(prefs Preferences) Preferences {
	if lang := d.audioLanguage(); lang != "" && len(prefs.AudioLanguages) == 0 {
		prefs.AudioLanguages = []string{lang}
	}
	if prefs.SubtitleMode != "" {
		return prefs
	}
	switch d.SubtitleMode {
	case "forced_only":
		prefs.SubtitleMode = "forced"
	case "always":
		prefs.SubtitleMode = "on"
	case "foreign_only":
		prefs.SubtitleMode = "foreign_only"
	default:
		prefs.SubtitleMode = "off"
	}
	if lang := d.subtitleLanguage(); lang != "" && len(prefs.SubtitleLanguages) == 0 {
		prefs.SubtitleLanguages = []string{lang}
	}
	return prefs
}

func (d Defaults) audioLanguage() string { return languageOrEmpty(d.AudioLanguage) }

func (d Defaults) subtitleLanguage() string { return languageOrEmpty(d.SubtitleLanguage) }

func languageOrEmpty(lang string) string {
	if lang == "none" {
		return ""
	}
	return lang
}

// DefaultsHolder keeps the server-wide defaults. A settings change replaces
// them while requests keep running; each request reads one consistent copy.
type DefaultsHolder struct {
	v atomic.Pointer[Defaults]
}

// NewDefaultsHolder returns a holder that starts with d.
func NewDefaultsHolder(d Defaults) *DefaultsHolder {
	h := &DefaultsHolder{}
	h.v.Store(&d)
	return h
}

// Get returns the current defaults.
func (h *DefaultsHolder) Get() Defaults { return *h.v.Load() }

// Set replaces the defaults.
func (h *DefaultsHolder) Set(d Defaults) { h.v.Store(&d) }
