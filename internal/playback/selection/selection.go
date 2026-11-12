// Package selection turns a probed file, a client's decoding profile and user
// preferences into the vod Target the stream engine should serve. It is pure:
// no HTTP, no storage and no engine state, so the rules can be tested against
// hand-built MediaInfo and the canned probe corpus.
package selection

import (
	"errors"
	"fmt"
	"strings"

	"github.com/kownip/moss/internal/platform/languagecode"
	"github.com/kownip/moss/internal/vodengine"
)

// ErrCannotPlay reports that no protocol/packager combination the client and
// the engine both support can serve the item. Use errors.Is; the returned
// *CannotPlayError carries the per-track reasons.
var ErrCannotPlay = errors.New("selection: cannot play")

// ErrInvalidSubtitle reports that a requested subtitle does not name a subtitle track
// of the file. It is a request error, not a refusal: the start endpoint turns
// it into a 400.
var ErrInvalidSubtitle = errors.New("selection: invalid subtitle")

const (
	// These bounds keep a hostile request body from turning validation into a
	// quadratic scan over huge lists.
	maxListLen  = 64
	maxLanguage = 35 // BCP 47 tags are shorter than this; ISO 639-2 is 3.
)

// Quality is the output quality the client asked for. original plays the file
// as it is and is the default; a preset forces a transcode.
type Quality string

const (
	QualityOriginal Quality = "original"
	Quality1080p    Quality = "1080p"
	Quality720p     Quality = "720p"
	Quality480p     Quality = "480p"
)

// qualityPresets is the one table that maps a preset to its transcode caps.
// The bitrates are vod's defaults for the height (DefaultTranscodeBitrate),
// written out so the contract does not drift when vod changes them.
var qualityPresets = map[Quality]preset{
	Quality1080p: {height: 1080, bitrate: 8_000_000},
	Quality720p:  {height: 720, bitrate: 4_000_000},
	Quality480p:  {height: 480, bitrate: 1_500_000},
}

type preset struct {
	height  int
	bitrate uint64
}

// ParseQuality turns the request's quality name into a Quality. The empty
// string is the default, original. auto is not a value yet, so it is rejected
// like every other name the table does not hold.
func ParseQuality(raw string) (Quality, error) {
	if raw == "" {
		return QualityOriginal, nil
	}
	q := Quality(raw)
	if q == QualityOriginal {
		return q, nil
	}
	if _, ok := qualityPresets[q]; ok {
		return q, nil
	}
	return "", fmt.Errorf("selection: unknown quality %q: want original, 1080p, 720p or 480p", raw)
}

// qualityPreset returns the table entry for q, if any. The empty string and
// original both mean "no preset".
func qualityPreset(q Quality) (preset, bool, error) {
	switch q {
	case "", QualityOriginal:
		return preset{}, false, nil
	}
	p, ok := qualityPresets[q]
	if !ok {
		return preset{}, false, fmt.Errorf("selection: unknown quality %q", q)
	}
	return p, true, nil
}

// TranscodeReason explains why Select asked for a transcode. It becomes the
// response's transcode_reason.
type TranscodeReason string

const (
	TranscodeReasonCodecUnsupported TranscodeReason = "codec_unsupported"
	TranscodeReasonQuality          TranscodeReason = "quality"
	TranscodeReasonResolution       TranscodeReason = "resolution"
	TranscodeReasonBurnSubtitle     TranscodeReason = "burn_subtitle"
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
	// SubtitleTrack is an explicit per-file selection, supplied by the playback request.
	SubtitleTrack int `json:"-"`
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
// the chosen per-type track numbers, the engine's verdict, how the stream is
// produced and tracks that were refused before or during evaluation.
type Selection struct {
	Target   vodengine.Target  `json:"target"`
	Video    int               `json:"video"`
	Audio    int               `json:"audio"`
	Subtitle int               `json:"subtitle"`
	Verdict  vodengine.Verdict `json:"verdict"`
	Mode     vodengine.Mode    `json:"mode"`
	// TranscodeReason is empty for a remux and set for a transcode.
	TranscodeReason TranscodeReason    `json:"transcode_reason,omitempty"`
	Unavailable     []UnavailableTrack `json:"unavailable,omitempty"`
}

// CannotPlayError reports that every viable target was refused. Reasons is one
// entry per track the engine could explain; Err keeps the last transport-level
// failure (for example a CanServe error) for logs.
type CannotPlayError struct {
	Reasons []UnavailableTrack
	Err     error
	// Message says in words why nothing plays, for a track outside the client's
	// profile. It is empty when the refusal has no such cause.
	Message string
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

// targetOrder is the only order in which remux combinations are tried. It is
// fixed so that selection is deterministic across requests and restarts; the
// engine's preferred target (hls+fmp4) comes first.
var targetOrder = []struct {
	protocol vodengine.Protocol
	packager vodengine.Packager
}{
	{vodengine.ProtocolHLS, vodengine.PackagerFMP4},
	{vodengine.ProtocolHLS, vodengine.PackagerMPEGTS},
	{vodengine.ProtocolDASH, vodengine.PackagerFMP4},
	{vodengine.ProtocolDASH, vodengine.PackagerWebM},
}

// transcodeOrder is the only order in which transcodes are tried. fMP4 is
// vod's preferred HLS container; MPEG-TS serves clients whose profile lists
// nothing else.
var transcodeOrder = []struct {
	protocol vodengine.Protocol
	packager vodengine.Packager
}{
	{vodengine.ProtocolHLS, vodengine.PackagerFMP4},
	{vodengine.ProtocolHLS, vodengine.PackagerMPEGTS},
}

// audioOnlyCodec is the codec an audio-only transcode converts to: AAC, which
// every client that decodes anything decodes, and the one vod's build requires.
const audioOnlyCodec = "aac"

// transcodeVideoCodec is the only output codec vod's build accepts.
const transcodeVideoCodec = "h264"

// Select picks tracks and a packaging for info, with no server-wide defaults.
// See SelectWithDefaults for the arguments.
func Select(info *vodengine.MediaInfo, caps vodengine.Capabilities, profile ClientProfile, prefs Preferences, quality Quality, burn int, canServe func(*vodengine.MediaInfo, vodengine.Target) (vodengine.Verdict, error)) (Selection, error) {
	return SelectWithDefaults(info, caps, profile, prefs, quality, burn, canServe, Defaults{})
}

// SelectWithDefaults picks tracks and a packaging for info. canServe is usually
// the method value of a vodengine.Engine, so the aliased types keep this package
// free of a direct vod import. d fills in what prefs leaves open: see Defaults.
//
// quality is the client's request: original tries a remux first and only
// transcodes when no remux target is playable; a preset transcodes at that
// preset and keeps the remux as a fallback. When the engine advertises no
// transcode section, quality is ignored and selection behaves as it did before
// transcoding existed.
//
// burn is the burn_subtitle request: the subtitle track number to draw into a
// transcoded picture. Zero burns nothing. A burn always forces a transcode and,
// unlike a quality preset, has no remux fallback: dropping the subtitle
// silently is worse than a refusal. Unknown track numbers are ErrInvalidSubtitle.
func SelectWithDefaults(info *vodengine.MediaInfo, caps vodengine.Capabilities, profile ClientProfile, prefs Preferences, quality Quality, burn int, canServe func(*vodengine.MediaInfo, vodengine.Target) (vodengine.Verdict, error), d Defaults) (Selection, error) {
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
	prefs = d.apply(prefs)
	preset, forced, err := qualityPreset(quality)
	if err != nil {
		return Selection{}, err
	}
	if err := validateBurnSubtitle(info.Tracks, burn); err != nil {
		return Selection{}, err
	}
	if err := validateBurnSubtitle(info.Tracks, prefs.SubtitleTrack); err != nil {
		return Selection{}, err
	}

	video := chooseVideo(info.Tracks, profile)
	audio := chooseAudio(info.Tracks, prefs.AudioLanguages, !d.AudioNoDefaultTrack)
	subtitle := chooseSubtitle(info.Tracks, audio, prefs)
	if prefs.SubtitleTrack > 0 {
		subtitle = prefs.SubtitleTrack
	}
	if burn > 0 {
		// The burned track is the selected subtitle, but vod refuses a Target
		// that both selects and burns the same track, so Target.Subtitle stays
		// 0 and the track is carried by Transcode.BurnSubtitle alone.
		subtitle = burn
	}
	unavailable := imageSubtitles(info.Tracks)
	if burn > 0 {
		// The burned track is served, so it is not unavailable as image-based.
		unavailable = withoutTrack(unavailable, string(vodengine.TrackSubtitle), burn)
	}

	target := vodengine.Target{
		Video:        video,
		Audio:        audio,
		Subtitle:     subtitle,
		OnlySelected: true,
	}
	if burn > 0 || subtitleIsRawPGS(info.Tracks, subtitle) {
		// A burned track rides in Transcode.BurnSubtitle, and a raw PGS track
		// is fetched beside the manifest; CanServe refuses either as a
		// selected track, so neither goes into the Target.
		target.Subtitle = 0
	}

	var lastErr error
	var remuxReasons, transcodeReasons []UnavailableTrack

	tryTranscode := func(reason TranscodeReason) (Selection, bool) {
		// Transcoding re-encodes the selected video; without one, or with the
		// capability section nil, there is nothing to ask the engine for.
		if caps.Transcode == nil || video == 0 {
			return Selection{}, false
		}
		for _, combo := range transcodeOrder {
			if !profileAllows(profile, combo.protocol, combo.packager) ||
				!transcodeSupports(caps, combo.protocol, combo.packager) {
				continue
			}
			target.Protocol = combo.protocol
			target.Packager = combo.packager
			target.Transcode = transcodeSpec(preset, transcodeProfile(profile, info.Tracks, video), burn)

			verdict, err := canServe(info, target)
			if err != nil {
				lastErr = err
				continue
			}
			if verdict.OK {
				mode := verdict.Mode
				if mode == "" {
					mode = vodengine.ModeTranscode
				}
				return Selection{
					Target:          target,
					Video:           video,
					Audio:           audio,
					Subtitle:        subtitle,
					Verdict:         verdict,
					Mode:            mode,
					TranscodeReason: reason,
					// A transcode serves only the selected tracks, so the
					// engine's per-track reasons for the rest are informative.
					Unavailable: mergeUnavailable(unavailable, verdictReasons(info.Tracks, verdict)),
				}, true
			}
			if len(verdict.Tracks) > 0 {
				transcodeReasons = verdictReasons(info.Tracks, verdict)
			}
		}
		target.Transcode = nil
		return Selection{}, false
	}

	// tryAudioTranscode converts only the selected audio to AAC and leaves the
	// video on the remux path (vod backlog B7). It is for a client whose profile
	// excludes the audio codec but takes the video as it is.
	tryAudioTranscode := func() (Selection, bool) {
		if caps.Transcode == nil || audio == 0 ||
			!containsString(caps.Transcode.AudioOnly, audioOnlyCodec) ||
			!codecListAllows(profile.AudioCodecs, audioOnlyCodec, "mp4a.40.2") ||
			!profileAllows(profile, vodengine.ProtocolHLS, vodengine.PackagerFMP4) ||
			!transcodeSupports(caps, vodengine.ProtocolHLS, vodengine.PackagerFMP4) {
			return Selection{}, false
		}
		t := target
		t.Protocol, t.Packager = vodengine.ProtocolHLS, vodengine.PackagerFMP4
		t.AudioTranscode = audioTranscodeSpec(info.Tracks, audio)
		verdict, err := canServe(info, t)
		if err != nil {
			lastErr = err
			return Selection{}, false
		}
		if !verdict.OK {
			if len(verdict.Tracks) > 0 {
				transcodeReasons = verdictReasons(info.Tracks, verdict)
			}
			return Selection{}, false
		}
		mode := verdict.Mode
		if mode == "" {
			mode = vodengine.ModeTranscode
		}
		return Selection{
			Target:          t,
			Video:           video,
			Audio:           audio,
			Subtitle:        subtitle,
			Verdict:         verdict,
			Mode:            mode,
			TranscodeReason: TranscodeReasonCodecUnsupported,
			Unavailable:     mergeUnavailable(unavailable, verdictReasons(info.Tracks, verdict)),
		}, true
	}

	// Burn-in is all or nothing: no remux target can draw a subtitle into the
	// picture, so a refused transcode is the final answer rather than a silent
	// fallback to a stream without subtitles.
	if burn > 0 {
		if sel, ok := tryTranscode(TranscodeReasonBurnSubtitle); ok {
			return sel, nil
		}
		reasons := transcodeReasons
		if len(reasons) == 0 && caps.Transcode == nil {
			reasons = []UnavailableTrack{{
				Type:   string(vodengine.TrackSubtitle),
				Number: burn,
				Reason: string(vodengine.ReasonTranscodeUnavailable),
			}}
		}
		return Selection{}, &CannotPlayError{Reasons: reasons, Err: lastErr}
	}

	transcodeTried := false
	if forced {
		transcodeTried = true
		if sel, ok := tryTranscode(TranscodeReasonQuality); ok {
			return sel, nil
		}
	}

	// The engine can remux more than a client can decode (HEVC into fMP4, say), so a
	// remux it accepts is not proof the client plays it. When a selected track is
	// outside the profile's codecs, transcode first; if that is refused, the remux
	// below is still tried, as it was before.
	//
	// A track outside the profile is different: the client cannot play that
	// stream at all, so a remux of it is never returned. When only the audio is
	// outside, it is converted alone and the video stays a remux; the full
	// transcode follows, and a refusal of both is cannot_play.
	audioExcluded := !audioFitsProfile(info.Tracks, audio, profile)
	videoExcluded := !videoFitsProfile(info.Tracks, video, profile)
	excluded := audioExcluded || videoExcluded
	// A video that is only too large is a resolution transcode; any unsupported
	// codec makes it a codec one.
	mismatch := TranscodeReasonCodecUnsupported
	if !audioExcluded && videoExcluded && videoCodecFits(info.Tracks, video, profile) {
		mismatch = TranscodeReasonResolution
	}
	if !transcodeTried && !tracksFitProfile(info.Tracks, video, audio, profile) {
		transcodeTried = true
		if audioExcluded && videoFitsProfile(info.Tracks, video, profile) {
			if sel, ok := tryAudioTranscode(); ok {
				return sel, nil
			}
		}
		if sel, ok := tryTranscode(mismatch); ok {
			return sel, nil
		}
	}

	for _, combo := range targetOrder {
		if excluded {
			break
		}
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
			mode := verdict.Mode
			if mode == "" {
				mode = vodengine.ModeRemux
			}
			return Selection{
				Target:      target,
				Video:       video,
				Audio:       audio,
				Subtitle:    subtitle,
				Verdict:     verdict,
				Mode:        mode,
				Unavailable: unavailable,
			}, nil
		}
		if len(verdict.Tracks) > 0 {
			remuxReasons = verdictReasons(info.Tracks, verdict)
		}
	}

	if !transcodeTried {
		if sel, ok := tryTranscode(mismatch); ok {
			return sel, nil
		}
	}

	reasons := remuxReasons
	if excluded {
		// The remux was never tried, so its reasons would be stale or empty.
		reasons = transcodeReasons
	}
	if len(reasons) == 0 {
		reasons = transcodeReasons
	}
	if len(reasons) == 0 && excluded {
		reason := vodengine.ReasonCodecUnsupportedForTarget
		if caps.Transcode == nil {
			reason = vodengine.ReasonTranscodeUnavailable
		}
		if videoExcluded {
			videoReason := string(reason)
			if videoCodecFits(info.Tracks, video, profile) && caps.Transcode != nil {
				videoReason = ReasonResolutionExceeded
			}
			reasons = append(reasons, UnavailableTrack{Type: string(vodengine.TrackVideo), Number: video, Reason: videoReason})
		}
		if audioExcluded {
			reasons = append(reasons, UnavailableTrack{Type: string(vodengine.TrackAudio), Number: audio, Reason: string(reason)})
		}
	}
	if len(reasons) == 0 {
		reasons = unavailable
	}
	cp := &CannotPlayError{Reasons: reasons, Err: lastErr}
	if excluded {
		cp.Message = excludedMessage(info.Tracks, video, audio, videoExcluded, audioExcluded, caps.Transcode != nil, profile)
	}
	return Selection{}, cp
}

// audioTranscodeSpec is the AAC conversion of the audio track with the given
// number: the source's channel count up to 5.1 (stereo when the probe has none),
// at a bitrate that keeps AAC transparent for that layout.
func audioTranscodeSpec(tracks []vodengine.Track, audio int) *vodengine.AudioTranscodeSpec {
	channels := 2
	for i := range tracks {
		t := &tracks[i]
		if t.Type == vodengine.TrackAudio && t.Number == audio && t.Audio != nil && t.Audio.Channels > 0 {
			channels = t.Audio.Channels
		}
	}
	if channels > 6 {
		channels = 6
	}
	bitrate := uint64(128_000)
	switch {
	case channels >= 6:
		bitrate = 384_000
	case channels > 2:
		bitrate = 256_000
	case channels == 1:
		bitrate = 96_000
	}
	return &vodengine.AudioTranscodeSpec{Codec: audioOnlyCodec, Channels: channels, BitrateBPS: bitrate}
}

func containsString(list []string, want string) bool {
	for _, v := range list {
		if v == want {
			return true
		}
	}
	return false
}

// codecListAllows reports whether a profile codec list admits a codec by any of
// its names. An empty list filters nothing.
func codecListAllows(list []string, names ...string) bool {
	if len(list) == 0 {
		return true
	}
	for _, a := range list {
		a = strings.ToLower(strings.TrimSpace(a))
		for _, n := range names {
			if a == n || (codecFamily(a) != "" && codecFamily(a) == codecFamily(n) && !codecDetailed(a)) {
				return true
			}
		}
	}
	return false
}

// audioFitsProfile reports whether the selected audio track is in the profile's
// codecs. No audio track selected fits.
func audioFitsProfile(tracks []vodengine.Track, audio int, profile ClientProfile) bool {
	return tracksFitProfile(tracks, 0, audio, profile)
}

// videoFitsProfile is audioFitsProfile for the selected video track.
func videoFitsProfile(tracks []vodengine.Track, video int, profile ClientProfile) bool {
	return tracksFitProfile(tracks, video, 0, profile)
}

// transcodeSpec builds the engine request from the preset (if any), the
// client's own height limit (taking the smaller cap) and the burn-in track.
// vod has no width in its spec, so MaxWidth cannot tighten it; an
// original-quality fallback has no preset height and lets vod keep the source
// height within the profile's cap.
func transcodeSpec(p preset, profile ClientProfile, burn int) *vodengine.TranscodeSpec {
	height := p.height
	if height == 0 || (profile.MaxHeight > 0 && profile.MaxHeight < height) {
		height = profile.MaxHeight
	}
	height = transcodeHeight(height)
	return &vodengine.TranscodeSpec{
		VideoCodec:    transcodeVideoCodec,
		MaxHeight:     height,
		MaxBitrateBPS: p.bitrate,
		BurnSubtitle:  burn,
	}
}

// validateBurnSubtitle checks that burn names a subtitle track. Zero means
// "burn nothing"; any other value must match a Track.Number of a subtitle
// track, because vod refuses a burn spec that names anything else.
func validateBurnSubtitle(tracks []vodengine.Track, burn int) error {
	if burn == 0 {
		return nil
	}
	for i := range tracks {
		if tracks[i].Type == vodengine.TrackSubtitle && tracks[i].Number == burn {
			return nil
		}
	}
	return fmt.Errorf("%w: %d is not a subtitle track", ErrInvalidSubtitle, burn)
}

// transcodeHeight folds a height cap into vod's valid range: even and in
// [144, 4320]. Zero means "keep the source height".
func transcodeHeight(height int) int {
	if height <= 0 {
		return 0
	}
	if height > 4320 {
		height = 4320
	}
	if height < 144 {
		height = 144
	}
	if height%2 != 0 {
		height--
	}
	return height
}

func subtitleIsRawPGS(tracks []vodengine.Track, number int) bool {
	for i := range tracks {
		if tracks[i].Type == vodengine.TrackSubtitle && tracks[i].Number == number {
			return IsRawPGS(tracks[i])
		}
	}
	return false
}

// withoutTrack returns list without the entry for one track. It is used for a
// burned-in subtitle, which imageSubtitles would otherwise report unavailable.
func withoutTrack(list []UnavailableTrack, typ string, number int) []UnavailableTrack {
	out := make([]UnavailableTrack, 0, len(list))
	for _, entry := range list {
		if entry.Type == typ && entry.Number == number {
			continue
		}
		out = append(out, entry)
	}
	return out
}

// mergeUnavailable appends extra to base, skipping tracks base already names.
func mergeUnavailable(base, extra []UnavailableTrack) []UnavailableTrack {
	for _, e := range extra {
		known := false
		for _, b := range base {
			if b.Type == e.Type && b.Number == e.Number {
				known = true
				break
			}
		}
		if !known {
			base = append(base, e)
		}
	}
	return base
}

// transcodeSupports reports whether the engine advertises this
// protocol/packager pair as a transcode target. A nil section disables
// transcoding entirely.
func transcodeSupports(caps vodengine.Capabilities, protocol vodengine.Protocol, packager vodengine.Packager) bool {
	if caps.Transcode == nil {
		return false
	}
	for _, t := range caps.Transcode.Targets {
		if t.Protocol == protocol && t.Packager == packager {
			return true
		}
	}
	return false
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
// default when useDefault is set, then the first track. It intentionally ignores the codec: the
// engine's verdict, not the client profile, decides whether audio is servable.
func chooseAudio(tracks []vodengine.Track, languages []string, useDefault bool) int {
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
	if useDefault && defaultTrack != 0 {
		return defaultTrack
	}
	return first
}

// chooseSubtitle applies the three modes. Within one match a text track wins
// over a PGS track that vod serves raw; other image-based tracks are never
// returned and Select reports them as unavailable.
func chooseSubtitle(tracks []vodengine.Track, audio int, prefs Preferences) int {
	mode := prefs.SubtitleMode
	if mode == "" {
		mode = "off"
	}
	if mode == "off" {
		return 0
	}
	audioLanguage := languageOf(tracks, vodengine.TrackAudio, audio)

	if mode == "foreign_only" {
		// Subtitles only when the audio is not in a subtitle language. With no
		// subtitle language there is nothing to match, so foreign_only stays off.
		if len(prefs.SubtitleLanguages) == 0 {
			return 0
		}
		for _, want := range prefs.SubtitleLanguages {
			if normalizeLanguage(want) == audioLanguage {
				return 0
			}
		}
		mode = "on"
	}

	if mode == "forced" {
		return firstSubtitle(tracks, func(t *vodengine.Track) bool {
			return t.Forced && normalizeLanguage(t.Language) == audioLanguage
		})
	}

	// On: first preferred language in preference order, then track order.
	for _, want := range prefs.SubtitleLanguages {
		want = normalizeLanguage(want)
		if n := firstSubtitle(tracks, func(t *vodengine.Track) bool {
			return normalizeLanguage(t.Language) == want
		}); n != 0 {
			return n
		}
	}
	// An explicit "on" with no language list means "any subtitle".
	if len(prefs.SubtitleLanguages) == 0 {
		return firstSubtitle(tracks, func(*vodengine.Track) bool { return true })
	}
	return 0
}

// firstSubtitle returns the first servable subtitle track matching match,
// trying text tracks before raw PGS ones. Zero means none.
func firstSubtitle(tracks []vodengine.Track, match func(*vodengine.Track) bool) int {
	pgs := 0
	for i := range tracks {
		t := &tracks[i]
		if t.Type != vodengine.TrackSubtitle || !match(t) {
			continue
		}
		if !isImageSubtitle(*t) {
			return t.Number
		}
		if pgs == 0 && IsRawPGS(*t) {
			pgs = t.Number
		}
	}
	return pgs
}

// IsRawPGS reports whether vod serves t as a raw .sup stream: a PGS track
// whose probe names the route. MP4 PGS has none and stays unavailable.
func IsRawPGS(t vodengine.Track) bool {
	if t.RawSubtitle == "" {
		return false
	}
	for _, name := range []string{t.SubtitleFormat, t.CodecName} {
		switch strings.ToLower(strings.TrimSpace(name)) {
		case "pgs", "hdmv_pgs_subtitle", "pgssub":
			return true
		}
	}
	return false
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

// tracksFitProfile reports whether the selected video and audio tracks are in the
// codecs the profile lists. An empty list filters nothing, and track 0 means none
// was selected.
func tracksFitProfile(tracks []vodengine.Track, video, audio int, profile ClientProfile) bool {
	for i := range tracks {
		t := &tracks[i]
		switch {
		case t.Type == vodengine.TrackVideo && t.Number == video:
			if !codecAllowed(t, profile.VideoCodecs) || !videoWithinLimits(t, profile) {
				return false
			}
		case t.Type == vodengine.TrackAudio && t.Number == audio:
			if !codecAllowed(t, profile.AudioCodecs) {
				return false
			}
		}
	}
	return true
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
		if sameCodecFamily(a, name, full) {
			return true
		}
	}
	return false
}

// codecFamilies maps the spellings clients use to the short name vod's probe
// reports. The head of an RFC 6381 string (the part before the first dot) is
// looked up here; "mp4a" is resolved by its object type in codecFamily.
var codecFamilies = map[string]string{
	"h264": "h264", "avc": "h264", "avc1": "h264", "avc3": "h264",
	"hevc": "hevc", "h265": "hevc", "hvc1": "hevc", "hev1": "hevc",
	"av1": "av1", "av01": "av1",
	"vp8": "vp8", "vp9": "vp9", "vp09": "vp9",
	"aac": "aac", "mp3": "mp3",
	"ac3": "ac3", "ac-3": "ac3",
	"eac3": "eac3", "ec-3": "eac3", "ec3": "eac3", "e-ac-3": "eac3",
	"dts": "dts", "dca": "dts", "dtsc": "dts", "dtse": "dts", "dtsh": "dts", "dtsl": "dts",
	"truehd": "truehd", "mlpa": "truehd",
	"flac": "flac", "opus": "opus", "vorbis": "vorbis",
}

// codecFamily is the short codec name behind a client or probe spelling, or ""
// when the spelling is not one it knows.
func codecFamily(spelling string) string {
	s := strings.ToLower(strings.TrimSpace(spelling))
	s = strings.ReplaceAll(s, "h.26", "h26")
	head, rest, _ := strings.Cut(s, ".")
	if head == "mp4a" {
		oti, _, _ := strings.Cut(rest, ".")
		switch oti {
		case "", "40":
			return "aac"
		case "69", "6b":
			return "mp3"
		case "a5":
			return "ac3"
		case "a6":
			return "eac3"
		}
		return ""
	}
	return codecFamilies[head]
}

// codecDetailed reports whether a spelling carries profile or level detail
// ("hvc1.1.6.L93.B0"), which is a limit and not just a codec name. An mp4a
// string names its codec by its object type, so "mp4a.69" is not detailed.
func codecDetailed(spelling string) bool {
	s := strings.ToLower(strings.TrimSpace(spelling))
	s = strings.ReplaceAll(s, "h.26", "h26")
	head, rest, found := strings.Cut(s, ".")
	if !found {
		return false
	}
	if head == "mp4a" && !strings.Contains(rest, ".") {
		return false
	}
	return true
}

// sameCodecFamily reports whether a profile entry names the track's codec under
// another spelling. An entry with profile or level detail still has to match
// the probe's own string exactly (the callers check that), unless the probe has
// no detail to compare it with (vp9 and opus carry none).
func sameCodecFamily(entry, name, full string) bool {
	fam := codecFamily(entry)
	if fam == "" || (fam != codecFamily(name) && fam != codecFamily(full)) {
		return false
	}
	return !codecDetailed(entry) || !codecDetailed(full)
}

// normalizeLanguage uses the same canonical track codes as the series inventory.
func normalizeLanguage(lang string) string { return languagecode.Normalize(lang) }

// ReasonResolutionExceeded is the UnavailableTrack reason for a video larger
// than the profile's max_width or max_height when no downscale was available.
const ReasonResolutionExceeded = "resolution_exceeded"

// videoCodecFits is whether the selected video's codec is in the profile,
// whatever its size.
func videoCodecFits(tracks []vodengine.Track, video int, profile ClientProfile) bool {
	for i := range tracks {
		t := &tracks[i]
		if t.Type == vodengine.TrackVideo && t.Number == video {
			return codecAllowed(t, profile.VideoCodecs)
		}
	}
	return true
}

// excludedMessage says why a stream that the client cannot decode or show was
// refused rather than remuxed: which codec or size, and whether the server could
// have converted it.
func excludedMessage(tracks []vodengine.Track, video, audio int, videoExcluded, audioExcluded, transcodeOn bool, profile ClientProfile) string {
	var parts []string
	for i := range tracks {
		t := &tracks[i]
		switch {
		case videoExcluded && t.Type == vodengine.TrackVideo && t.Number == video:
			if codecAllowed(t, profile.VideoCodecs) && t.Video != nil {
				parts = append(parts, fmt.Sprintf("video is %dx%d, larger than the %s this client can show", t.Video.Width, t.Video.Height, limitLabel(profile)))
			} else {
				parts = append(parts, "video "+codecLabel(t)+" isn't supported by this client")
			}
		case audioExcluded && t.Type == vodengine.TrackAudio && t.Number == audio:
			parts = append(parts, "audio "+codecLabel(t)+" isn't supported by this client")
		}
	}
	if len(parts) == 0 {
		return ""
	}
	what := strings.Join(parts, " and its ")
	if transcodeOn {
		return fmt.Sprintf("This file's %s, and the server couldn't convert it.", what)
	}
	return fmt.Sprintf("This file's %s, and transcoding is turned off on the server.", what)
}

// limitLabel words the profile's size limit: "1920x1080", or one side when
// only one is set.
func limitLabel(p ClientProfile) string {
	switch {
	case p.MaxWidth > 0 && p.MaxHeight > 0:
		return fmt.Sprintf("%dx%d", p.MaxWidth, p.MaxHeight)
	case p.MaxWidth > 0:
		return fmt.Sprintf("%d pixels wide", p.MaxWidth)
	default:
		return fmt.Sprintf("%d pixels tall", p.MaxHeight)
	}
}

func codecLabel(t *vodengine.Track) string {
	name := t.CodecName
	if name == "" {
		name = t.Codec
	}
	if name == "" {
		return "codec"
	}
	return name + " codec"
}

// videoWithinLimits reports whether the track fits the profile's max_width and
// max_height. A track the probe gave no size for is taken to fit.
func videoWithinLimits(t *vodengine.Track, profile ClientProfile) bool {
	if t.Video == nil {
		return true
	}
	return (profile.MaxWidth <= 0 || t.Video.Width <= profile.MaxWidth) &&
		(profile.MaxHeight <= 0 || t.Video.Height <= profile.MaxHeight)
}

// transcodeProfile is the profile with MaxHeight tightened so a transcode of
// the selected video fits max_width as well: vod's spec has a height cap and no
// width, so the width limit is turned into the height that keeps the aspect.
func transcodeProfile(profile ClientProfile, tracks []vodengine.Track, video int) ClientProfile {
	if profile.MaxWidth <= 0 {
		return profile
	}
	for i := range tracks {
		t := &tracks[i]
		if t.Type != vodengine.TrackVideo || t.Number != video || t.Video == nil || t.Video.Width <= 0 || t.Video.Height <= 0 {
			continue
		}
		if t.Video.Width > profile.MaxWidth {
			h := profile.MaxWidth * t.Video.Height / t.Video.Width
			if profile.MaxHeight <= 0 || h < profile.MaxHeight {
				profile.MaxHeight = h
			}
		}
		break
	}
	return profile
}
