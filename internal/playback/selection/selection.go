// Package selection turns a probed file, a client's decoding profile and user
// preferences into the vod Target the stream engine should serve. It is pure:
// no HTTP, no storage and no engine state, so the rules can be tested against
// hand-built MediaInfo and the canned probe corpus.
package selection

import (
	"errors"
	"fmt"
	"strings"

	"github.com/kownip/moss/internal/vodengine"
)

// ErrCannotPlay reports that no protocol/packager combination the client and
// the engine both support can serve the item. Use errors.Is; the returned
// *CannotPlayError carries the per-track reasons.
var ErrCannotPlay = errors.New("selection: cannot play")

const (
	// These bounds keep a hostile request body from turning validation into a
	// quadratic scan over huge lists.
	maxListLen  = 64
	maxLanguage = 35 // BCP 47 tags are shorter than this; ISO 639-2 is 3.
)

// ClientProfile is what the client says it can decode. It is deliberately
// small: the server intersects it with vod's Capabilities, so it never has to
// mirror the capability matrix.
type ClientProfile struct {
	Protocols       []vodengine.Protocol `json:"protocols"`
	Packagers       []vodengine.Packager `json:"packagers"`
	VideoCodecs     []string             `json:"video_codecs"`
	AudioCodecs     []string             `json:"audio_codecs"`
	MaxWidth        int                  `json:"max_width,omitempty"`
	MaxHeight       int                  `json:"max_height,omitempty"`
	SubtitleFormats []string             `json:"subtitle_formats,omitempty"`
}

// Validate rejects profiles that cannot describe a real client. Unknown
// protocol or packager names are errors rather than silently unusable entries.
func (p ClientProfile) Validate() error {
	if len(p.Protocols) == 0 {
		return errors.New("selection: profile: at least one protocol is required")
	}
	if len(p.Protocols) > maxListLen || len(p.Packagers) > maxListLen ||
		len(p.VideoCodecs) > maxListLen || len(p.AudioCodecs) > maxListLen ||
		len(p.SubtitleFormats) > maxListLen {
		return fmt.Errorf("selection: profile: list longer than %d entries", maxListLen)
	}
	for _, protocol := range p.Protocols {
		switch protocol {
		case vodengine.ProtocolHLS, vodengine.ProtocolDASH:
		default:
			return fmt.Errorf("selection: profile: unknown protocol %q", protocol)
		}
	}
	for _, packager := range p.Packagers {
		switch packager {
		case vodengine.PackagerMPEGTS, vodengine.PackagerFMP4, vodengine.PackagerWebM:
		default:
			return fmt.Errorf("selection: profile: unknown packager %q", packager)
		}
	}
	if p.MaxWidth < 0 || p.MaxHeight < 0 {
		return errors.New("selection: profile: max dimensions must not be negative")
	}
	if p.MaxWidth > 16384 || p.MaxHeight > 16384 {
		return errors.New("selection: profile: max dimensions are implausibly large")
	}
	for _, list := range [][]string{p.VideoCodecs, p.AudioCodecs, p.SubtitleFormats} {
		for _, v := range list {
			if strings.TrimSpace(v) == "" {
				return errors.New("selection: profile: empty codec or format name")
			}
		}
	}
	return nil
}

// Preferences is the user's saved choice for one playback. SubtitleMode empty
// means "off", matching the zero value a decoder leaves when the field is
// omitted.
type Preferences struct {
	AudioLanguages    []string `json:"audio_languages"`
	SubtitleLanguages []string `json:"subtitle_languages"`
	SubtitleMode      string   `json:"subtitle_mode"`
}

// Validate checks the mode and keeps language lists from being unbounded.
func (p Preferences) Validate() error {
	switch p.SubtitleMode {
	case "", "off", "forced", "on":
	default:
		return fmt.Errorf("selection: preferences: unknown subtitle mode %q", p.SubtitleMode)
	}
	if len(p.AudioLanguages) > maxListLen || len(p.SubtitleLanguages) > maxListLen {
		return fmt.Errorf("selection: preferences: language list longer than %d entries", maxListLen)
	}
	for _, list := range [][]string{p.AudioLanguages, p.SubtitleLanguages} {
		for _, lang := range list {
			trimmed := strings.TrimSpace(lang)
			if trimmed == "" {
				return errors.New("selection: preferences: empty language")
			}
			if len(trimmed) > maxLanguage {
				return fmt.Errorf("selection: preferences: language %q is too long", lang)
			}
		}
	}
	return nil
}

// UnavailableTrack is a track the client must not choose. Number is the
// per-type Track.Number target URLs use.
type UnavailableTrack struct {
	Type   string `json:"type"`
	Number int    `json:"number"`
	Reason string `json:"reason"`
}

// Selection is the result of Select: the Target to hand to CanServe/Location,
// the chosen per-type track numbers, the engine's verdict and tracks that were
// refused before or during evaluation.
type Selection struct {
	Target      vodengine.Target   `json:"target"`
	Video       int                `json:"video"`
	Audio       int                `json:"audio"`
	Subtitle    int                `json:"subtitle"`
	Verdict     vodengine.Verdict  `json:"verdict"`
	Unavailable []UnavailableTrack `json:"unavailable,omitempty"`
}

// CannotPlayError reports that every viable target was refused. Reasons is one
// entry per track the engine could explain; Err keeps the last transport-level
// failure (for example a CanServe error) for logs.
type CannotPlayError struct {
	Reasons []UnavailableTrack
	Err     error
}

func (e *CannotPlayError) Error() string {
	if e.Err != nil {
		return fmt.Sprintf("%s: %v", ErrCannotPlay, e.Err)
	}
	return ErrCannotPlay.Error()
}

// Unwrap makes errors.Is(err, ErrCannotPlay) hold even when the failure came
// from the engine rather than from an unplayable verdict.
func (e *CannotPlayError) Unwrap() error { return ErrCannotPlay }

// targetOrder is the only order in which combinations are tried. It is fixed
// so that selection is deterministic across requests and restarts; the engine's
// preferred target (hls+fmp4) comes first.
var targetOrder = []struct {
	protocol vodengine.Protocol
	packager vodengine.Packager
}{
	{vodengine.ProtocolHLS, vodengine.PackagerFMP4},
	{vodengine.ProtocolHLS, vodengine.PackagerMPEGTS},
	{vodengine.ProtocolDASH, vodengine.PackagerFMP4},
	{vodengine.ProtocolDASH, vodengine.PackagerWebM},
}

// Select picks tracks and a packaging for info. canServe is usually the method
// value of a vodengine.Engine, so the aliased types keep this package free of a
// direct vod import.
func Select(info *vodengine.MediaInfo, caps vodengine.Capabilities, profile ClientProfile, prefs Preferences, canServe func(*vodengine.MediaInfo, vodengine.Target) (vodengine.Verdict, error)) (Selection, error) {
	if info == nil {
		return Selection{}, errors.New("selection: nil MediaInfo")
	}
	if canServe == nil {
		return Selection{}, errors.New("selection: nil canServe")
	}
	if err := profile.Validate(); err != nil {
		return Selection{}, err
	}
	if err := prefs.Validate(); err != nil {
		return Selection{}, err
	}

	video := chooseVideo(info.Tracks, profile)
	audio := chooseAudio(info.Tracks, prefs.AudioLanguages)
	subtitle := chooseSubtitle(info.Tracks, audio, prefs)
	unavailable := imageSubtitles(info.Tracks)

	target := vodengine.Target{
		Video:        video,
		Audio:        audio,
		Subtitle:     subtitle,
		OnlySelected: true,
	}

	var lastErr error
	var reasons []UnavailableTrack
	for _, combo := range targetOrder {
		if !profileAllows(profile, combo.protocol, combo.packager) {
			continue
		}
		if !capsSupports(caps, combo.protocol, combo.packager) {
			continue
		}
		target.Protocol = combo.protocol
		target.Packager = combo.packager

		verdict, err := canServe(info, target)
		if err != nil {
			lastErr = err
			continue
		}
		if verdict.OK {
			return Selection{
				Target:      target,
				Video:       video,
				Audio:       audio,
				Subtitle:    subtitle,
				Verdict:     verdict,
				Unavailable: unavailable,
			}, nil
		}
		if len(verdict.Tracks) > 0 {
			reasons = verdictReasons(info.Tracks, verdict)
		}
	}

	if len(reasons) == 0 {
		reasons = unavailable
	}
	return Selection{}, &CannotPlayError{Reasons: reasons, Err: lastErr}
}

// chooseVideo returns the first video track the profile's codecs and limits
// allow, falling back to the first video track so a client with an incomplete
// profile still gets a stream the engine can refuse explicitly.
func chooseVideo(tracks []vodengine.Track, profile ClientProfile) int {
	first := 0
	for i := range tracks {
		t := &tracks[i]
		if t.Type != vodengine.TrackVideo {
			continue
		}
		if first == 0 {
			first = t.Number
		}
		if !codecAllowed(t, profile.VideoCodecs) {
			continue
		}
		if t.Video != nil {
			if profile.MaxWidth > 0 && t.Video.Width > profile.MaxWidth {
				continue
			}
			if profile.MaxHeight > 0 && t.Video.Height > profile.MaxHeight {
				continue
			}
		}
		return t.Number
	}
	return first
}

// chooseAudio tries the preferred languages in order, then the container's
// default, then the first track. It intentionally ignores the codec: the
// engine's verdict, not the client profile, decides whether audio is servable.
func chooseAudio(tracks []vodengine.Track, languages []string) int {
	var first, defaultTrack int
	for i := range tracks {
		t := &tracks[i]
		if t.Type != vodengine.TrackAudio {
			continue
		}
		if first == 0 {
			first = t.Number
		}
		if defaultTrack == 0 && t.Default {
			defaultTrack = t.Number
		}
	}
	for _, want := range languages {
		want = normalizeLanguage(want)
		for i := range tracks {
			t := &tracks[i]
			if t.Type == vodengine.TrackAudio && normalizeLanguage(t.Language) == want {
				return t.Number
			}
		}
	}
	if defaultTrack != 0 {
		return defaultTrack
	}
	return first
}

// chooseSubtitle applies the three modes. Image-based tracks are never
// returned; Select reports them as unavailable.
func chooseSubtitle(tracks []vodengine.Track, audio int, prefs Preferences) int {
	mode := prefs.SubtitleMode
	if mode == "" {
		mode = "off"
	}
	if mode == "off" {
		return 0
	}
	audioLanguage := languageOf(tracks, vodengine.TrackAudio, audio)

	if mode == "forced" {
		for i := range tracks {
			t := &tracks[i]
			if t.Type != vodengine.TrackSubtitle || !t.Forced || isImageSubtitle(*t) {
				continue
			}
			if normalizeLanguage(t.Language) == audioLanguage {
				return t.Number
			}
		}
		return 0
	}

	// On: first preferred language in preference order, then track order.
	for _, want := range prefs.SubtitleLanguages {
		want = normalizeLanguage(want)
		for i := range tracks {
			t := &tracks[i]
			if t.Type != vodengine.TrackSubtitle || isImageSubtitle(*t) {
				continue
			}
			if normalizeLanguage(t.Language) == want {
				return t.Number
			}
		}
	}
	// An explicit "on" with no language list means "any subtitle".
	if len(prefs.SubtitleLanguages) == 0 {
		for i := range tracks {
			t := &tracks[i]
			if t.Type == vodengine.TrackSubtitle && !isImageSubtitle(*t) {
				return t.Number
			}
		}
	}
	return 0
}

func languageOf(tracks []vodengine.Track, typ vodengine.TrackType, number int) string {
	if number == 0 {
		return ""
	}
	for i := range tracks {
		if tracks[i].Type == typ && tracks[i].Number == number {
			return normalizeLanguage(tracks[i].Language)
		}
	}
	return ""
}

// imageSubtitles reports every image-based subtitle track. They are refused by
// CanServe (ReasonSubtitleImageBased) and must never be part of a Target.
func imageSubtitles(tracks []vodengine.Track) []UnavailableTrack {
	var out []UnavailableTrack
	for i := range tracks {
		t := &tracks[i]
		if t.Type != vodengine.TrackSubtitle || !isImageSubtitle(*t) {
			continue
		}
		out = append(out, UnavailableTrack{
			Type:   string(t.Type),
			Number: t.Number,
			Reason: string(vodengine.ReasonSubtitleImageBased),
		})
	}
	return out
}

// isImageSubtitle covers the formats vod names in the capability matrix:
// PGS, VobSub and DVB. CodecName and SubtitleFormat are both checked because
// probe output uses different fields for Matroska and MP4.
func isImageSubtitle(t vodengine.Track) bool {
	for _, name := range []string{t.SubtitleFormat, t.CodecName} {
		name = strings.ToLower(strings.TrimSpace(name))
		switch {
		case name == "pgs", name == "hdmv_pgs_subtitle", name == "pgssub":
			return true
		case name == "vobsub", name == "dvd_subtitle", name == "dvdsub":
			return true
		case name == "dvb_subtitle", name == "dvbsub":
			return true
		}
	}
	return false
}

// capsSupports reports whether the engine advertises any codec for this
// protocol/packager pair. CanServe still has the final say per track.
func capsSupports(caps vodengine.Capabilities, protocol vodengine.Protocol, packager vodengine.Packager) bool {
	for _, entry := range caps.Entries {
		if entry.Target.Protocol == protocol && entry.Target.Packager == packager {
			if entry.Mode == "" || entry.Mode == vodengine.ModeRemux {
				return true
			}
		}
	}
	return false
}

func profileAllows(profile ClientProfile, protocol vodengine.Protocol, packager vodengine.Packager) bool {
	return containsProtocol(profile.Protocols, protocol) && containsPackager(profile.Packagers, packager)
}

func containsProtocol(list []vodengine.Protocol, want vodengine.Protocol) bool {
	for _, v := range list {
		if v == want {
			return true
		}
	}
	return false
}

func containsPackager(list []vodengine.Packager, want vodengine.Packager) bool {
	for _, v := range list {
		if v == want {
			return true
		}
	}
	return false
}

func verdictReasons(tracks []vodengine.Track, verdict vodengine.Verdict) []UnavailableTrack {
	byIndex := make(map[int]*vodengine.Track, len(tracks))
	for i := range tracks {
		byIndex[tracks[i].Index] = &tracks[i]
	}
	var out []UnavailableTrack
	for _, tv := range verdict.Tracks {
		if tv.Served || tv.Reason == "" {
			continue
		}
		t, ok := byIndex[tv.Index]
		if !ok {
			continue
		}
		out = append(out, UnavailableTrack{
			Type:   string(t.Type),
			Number: t.Number,
			Reason: string(tv.Reason),
		})
	}
	return out
}

// codecAllowed matches either the RFC 6381 Codec or the short CodecName, so a
// profile can say "h264" or "avc1.640028". An empty list means "no filter".
func codecAllowed(t *vodengine.Track, allowed []string) bool {
	if len(allowed) == 0 {
		return true
	}
	name := strings.ToLower(strings.TrimSpace(t.CodecName))
	full := strings.ToLower(strings.TrimSpace(t.Codec))
	for _, a := range allowed {
		a = strings.ToLower(strings.TrimSpace(a))
		if a == "" {
			continue
		}
		if a == name || a == full {
			return true
		}
		if full != "" && (strings.HasPrefix(full, a+".") || strings.HasPrefix(a, full+".")) {
			return true
		}
	}
	return false
}

// aliases folds the ISO 639-1 and 639-2 spellings of the languages the task
// names. The first part of a BCP 47 tag is enough for matching; regions and
// scripts do not distinguish tracks in this library.
var aliases = map[string]string{
	"en": "en", "eng": "en",
	"fr": "fr", "fre": "fr", "fra": "fr",
	"de": "de", "ger": "de", "deu": "de",
	"ja": "ja", "jpn": "ja",
	"es": "es", "spa": "es",
	"it": "it", "ita": "it",
	"zh": "zh", "chi": "zh", "zho": "zh",
	"ko": "ko", "kor": "ko",
	"pt": "pt", "por": "pt",
	"ru": "ru", "rus": "ru",
}

func normalizeLanguage(lang string) string {
	lang = strings.ToLower(strings.TrimSpace(lang))
	lang = strings.ReplaceAll(lang, "_", "-")
	if i := strings.IndexByte(lang, '-'); i > 0 {
		lang = lang[:i]
	}
	if canonical, ok := aliases[lang]; ok {
		return canonical
	}
	return lang
}
