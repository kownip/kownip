package vod

// Capabilities and CanServe (stage 5, docs/api.md §4).
//
// One rule table (internal/capability) answers two questions:
//
//   - CapabilityMatrix() advertises every (Target, codec_name) pair this build
//     can serve, generated from that table rather than hand-written in the DTO.
//   - CanServe() evaluates one probed MediaInfo against one Target with the
//     same table, so a caller cannot promise a codec the packager refuses.
//
// The table follows the confirmed Packager mapping in docs/api.md §4; where
// today's handler disagrees (backlog G1-G4, G8) the verdict is deliberately
// the mapping's answer, not the handler's. capabilities_test.go
// records those cells as known gaps and fails once the handler catches up.

import (
	"errors"
	"fmt"
	"sort"

	"github.com/kownip/vod/internal/capability"
	"github.com/kownip/vod/internal/transcode/ffargs"
	"github.com/kownip/vod/internal/transcode/spec"
)

// CapabilitiesVersion is bumped whenever the matrix changes. It is not the
// build version: a client caches the matrix against this number.
//
// 2 (task A1): dash+fmp4 gained MP3, DTS and FLAC (backlog G2/G3 closed).
// 3 (task B1b): every target gained the embedded text subtitle formats
// srt/ass/ssa, which are served as WebVTT renditions.
// 4 (task B1c): every target gained mov_text (ISO BMFF tx3g), also served as
// a WebVTT rendition.
// 5 (B6): transcode rows (Mode "transcode") and the Transcode section.
// 6 (B6c): hls+fmp4 joined hls+mpegts as a transcode target, so every output
// codec gained a second row.
// 7 (B8): Transcode.HWBackends (the hardware probe report) and a live HWAccel.
const CapabilitiesVersion = 7

// CapabilityMatrix returns the capability matrix this build advertises.
// Entries are sorted by protocol, packager and codec name, so the JSON is
// stable.
//
// It is named CapabilityMatrix, not Capabilities, because the DTO type of that
// name is already declared in api_types.go and Go does not let a function and
// a type share a package-level identifier.
func CapabilityMatrix() Capabilities {
	rows := capability.Entries()
	out := Capabilities{
		Version: CapabilitiesVersion,
		Entries: make([]CapabilityEntry, 0, len(rows)),
	}
	for _, row := range rows {
		out.Entries = append(out.Entries, CapabilityEntry{
			Target: Target{
				Protocol: Protocol(row.Target.Protocol),
				Packager: Packager(row.Target.Packager),
			},
			Codec: row.Codec,
			Mode:  ModeRemux,
		})
	}
	sortCapabilityEntries(out.Entries)
	return out
}

// sortCapabilityEntries orders matrix rows by protocol, packager and codec
// name. The sort is stable, so the remux row of a codec stays ahead of the
// transcode row an engine appends for it.
func sortCapabilityEntries(entries []CapabilityEntry) {
	sort.SliceStable(entries, func(i, j int) bool {
		a, b := entries[i], entries[j]
		if a.Target.Protocol != b.Target.Protocol {
			return a.Target.Protocol < b.Target.Protocol
		}
		if a.Target.Packager != b.Target.Packager {
			return a.Target.Packager < b.Target.Packager
		}
		return a.Codec < b.Codec
	})
}

// transcodeEntries are the capability rows a transcoding engine adds to the
// remux matrix: the output codecs (plan D6 and §6) on every protocol and
// packager v1 transcodes to — the MPEG-TS and the fMP4 HLS locations, which
// carry the same encoder output in a different container (B6c).
// extra lists the further output codecs (hevc, av1) the hardware encoders
// passed, offered on the fMP4 target only.
func transcodeEntries(extra []string) []CapabilityEntry {
	var out []CapabilityEntry
	for _, target := range transcodeTargets() {
		out = append(out,
			CapabilityEntry{Target: target, Codec: "aac", Mode: ModeTranscode},
			CapabilityEntry{Target: target, Codec: "h264", Mode: ModeTranscode},
		)
		if target.Packager == PackagerFMP4 {
			for _, c := range extra {
				out = append(out, CapabilityEntry{Target: target, Codec: c, Mode: ModeTranscode})
			}
		}
	}
	return out
}

// transcodeTargets are the protocol/packager pairs a -q URL can name. DASH and
// hardware encoders stay out of Phase 2 (plan §1).
func transcodeTargets() []Target {
	return []Target{
		{Protocol: ProtocolHLS, Packager: PackagerMPEGTS},
		{Protocol: ProtocolHLS, Packager: PackagerFMP4},
	}
}

// transcodeCapabilitiesFor is the Transcode section an engine advertises once
// ffmpeg passed Detect and Require. The values are this build's fixed output
// (plan §4.1): H.264 + AAC into HLS, MPEG-TS or fMP4, software only, no HDR.
func transcodeCapabilitiesFor(info ffargs.Info) *TranscodeCapabilities {
	return &TranscodeCapabilities{
		Targets:     transcodeTargets(),
		VideoCodecs: []string{"h264"},
		AudioCodecs: []string{"aac"},
		AudioOnly:   audioOnlyCodecs(info),
		AudioInputs: audioInputCodecs(info),
		BurnIn:      []string{"pgs", "vobsub"},
		MaxHeight:   2160,
		HDR:         false,
		HWAccel:     "",
		FFmpeg:      info.Version,
	}
}

// audioOnlyCodecs are the codecs AudioTranscode can write with the detected
// ffmpeg: AAC is required of every transcoding engine, E-AC-3 is listed when
// the binary has its encoder.
func audioOnlyCodecs(info ffargs.Info) []string {
	out := []string{"aac"}
	if info.Encoders["eac3"] {
		out = append(out, "eac3")
	}
	return out
}

// audioInputCodecs are the source audio codecs AudioTranscode accepts on this
// build: the static set, narrowed to what the detected ffmpeg can decode.
func audioInputCodecs(info ffargs.Info) []string {
	var out []string
	for name := range audioConvertInputs {
		if info.CanDecodeAudio(name) {
			out = append(out, name)
		}
	}
	sort.Strings(out)
	return out
}

// missingTranscodeDecoders names the codecs of transcodeVideoInputs that the
// detected ffmpeg has no decoder for. The static set is what CanServe answers
// "decodable", so an engine must not enable transcoding when the binary would
// contradict it.
func missingTranscodeDecoders(info ffargs.Info) []string {
	var missing []string
	for name := range transcodeVideoInputs {
		if !info.Decoders[name] {
			missing = append(missing, name)
		}
	}
	sort.Strings(missing)
	return missing
}

// CanServe reports whether t can serve info, with one TrackVerdict per
// MediaInfo track. It answers for an engine with transcoding available; an
// Engine answers for its own build through Engine.CanServe.
//
// Two failures are errors rather than verdicts:
//
//   - an unsupported protocol/packager pair (ErrUnsupportedFormat), and
//   - a Target naming a Track.Number that does not exist for its type. A
//     Number of 0 selects the default track (the first flagged default, else
//     the first of that type); subtitles have no default, so 0 selects none.
//
// A track is Served when it would appear in the manifest the Target maps to.
// With OnlySelected the manifest lists only the chosen/default tracks; without
// it every track stays listed, so every track is in scope for the OK test.
// A Target is OK when at least one A/V track is served and no in-scope track
// is refused. Subtitles of a file without A/V tracks are reported as
// subtitle_only: the stream target has nothing to play.
//
// A Target with Transcode set is decided by canServeTranscode (plan §4.4).
func CanServe(info *MediaInfo, t Target) (Verdict, error) {
	return canServe(info, t, true, false, nil)
}

// canServe is CanServe with the engine's transcode availability made explicit.
// On an engine without ffmpeg every transcode Target is refused with
// transcode_unavailable; remux answers do not depend on it. ff is what that
// ffmpeg reported about itself; nil means "assume it has every component the
// static tables name", which is what the package-level CanServe answers.
func canServe(info *MediaInfo, t Target, transcodeOn, hdrOK bool, ff *ffargs.Info) (Verdict, error) {
	if info == nil {
		return Verdict{}, errors.New("vod: nil MediaInfo")
	}
	if !capability.Valid(string(t.Protocol), string(t.Packager)) {
		return Verdict{}, fmt.Errorf("%w: %s+%s target", ErrUnsupportedFormat, t.Protocol, t.Packager)
	}
	for _, sel := range []struct {
		typ TrackType
		n   int
	}{
		{TrackVideo, t.Video},
		{TrackAudio, t.Audio},
		{TrackSubtitle, t.Subtitle},
	} {
		if err := validateTrackNumber(info, sel.typ, sel.n); err != nil {
			return Verdict{}, err
		}
	}
	if t.Transcode != nil {
		if t.AudioTranscode != nil {
			return Verdict{}, errAudioAndVideoTranscode
		}
		return canServeTranscode(info, t, transcodeOn, hdrOK)
	}
	if t.AudioTranscode != nil {
		return canServeAudioTranscode(info, t, transcodeOn, ff)
	}

	hasAV := false
	for i := range info.Tracks {
		if typ := info.Tracks[i].Type; typ == TrackVideo || typ == TrackAudio {
			hasAV = true
			break
		}
	}

	verdict := Verdict{
		Mode:   ModeRemux,
		Tracks: make([]TrackVerdict, 0, len(info.Tracks)),
	}
	served := make([]bool, len(info.Tracks))
	for i := range info.Tracks {
		tr := &info.Tracks[i]
		ok, reason := trackVerdict(tr, t.Protocol, t.Packager, hasAV)
		served[i] = ok
		tv := TrackVerdict{Index: tr.Index, Served: ok, Reason: reason}
		if ok {
			tv.Mode = ModeRemux
		}
		verdict.Tracks = append(verdict.Tracks, tv)
	}

	inScope := selectedIndexes(info, t)
	ok := hasAV
	anyAVServed := false
	for i := range info.Tracks {
		if served[i] && (info.Tracks[i].Type == TrackVideo || info.Tracks[i].Type == TrackAudio) {
			anyAVServed = true
		}
		if inScope[i] && !served[i] {
			ok = false
		}
	}
	verdict.OK = ok && anyAVServed
	return verdict, nil
}

// transcodeVideoInputs are the codec names the transcode path decodes. This is
// the static answer for CanServe; the engine's own Detect (B6 T8) is what proves
// the installed ffmpeg has these decoders.
var transcodeVideoInputs = map[string]bool{
	"h264": true, "hevc": true, "av1": true, "vp8": true, "vp9": true,
}

// audioConvertInputs are the audio codec names AudioTranscode decodes. Like
// transcodeVideoInputs it is the static answer for CanServe; the media files
// that matter here are the ones a browser cannot play (DTS, TrueHD), plus the
// common ones so a file with any of them can be converted when asked.
var audioConvertInputs = map[string]bool{
	"aac": true, "ac3": true, "eac3": true, "dts": true, "truehd": true,
	"flac": true, "opus": true, "vorbis": true, "mp3": true, "mp2": true,
	"pcm_s16le": true, "pcm_s24le": true, "pcm_s32le": true, "alac": true,
}

// burnInFormats are the image subtitle formats the filter graph can draw into
// the picture (plan §6). Every other image format is burn_in_unsupported.
var burnInFormats = map[string]bool{"pgs": true, "vobsub": true}

// canServeTranscode decides a Target with Transcode set (plan §4.4). The input
// errors come first and do not depend on the engine: a transcode that could
// never be named or run is an error whether or not ffmpeg is installed.
//
// Only the selected video, the selected audio and the burn-in subtitle are
// transcoded. Other video and audio tracks are not_selected and out of scope,
// and other image subtitles are subtitle_image_based and out of scope, so they
// do not make the verdict fail. Text subtitles keep the remux rules.
func canServeTranscode(info *MediaInfo, t Target, transcodeOn, hdrOK bool) (Verdict, error) {
	if err := checkTranscodeTarget(t); err != nil {
		return Verdict{}, err
	}
	burn := t.Transcode.BurnSubtitle
	burnIdx := -1
	if burn > 0 {
		burnIdx = pickTrack(info, TrackSubtitle, burn)
		if burnIdx < 0 {
			return Verdict{}, fmt.Errorf("vod: transcode burn subtitle %d is not a subtitle track", burn)
		}
		if t.Subtitle == burn {
			return Verdict{}, fmt.Errorf("vod: transcode burns subtitle %d and also selects it", burn)
		}
	}

	verdict := Verdict{
		Mode:   ModeTranscode,
		Tracks: make([]TrackVerdict, 0, len(info.Tracks)),
	}
	if !transcodeOn {
		for i := range info.Tracks {
			verdict.Tracks = append(verdict.Tracks, TrackVerdict{
				Index:  info.Tracks[i].Index,
				Reason: ReasonTranscodeUnavailable,
			})
		}
		return verdict, nil
	}

	videoIdx := pickTrack(info, TrackVideo, t.Video)
	audioIdx := -1
	if t.Audio > 0 {
		audioIdx = pickTrack(info, TrackAudio, t.Audio)
	}
	inSelection := selectedIndexes(info, t)

	ok := true
	for i := range info.Tracks {
		tr := &info.Tracks[i]
		var (
			served, burnIn, inScope bool
			reason                  Reason
			mode                    Mode
		)
		switch {
		case i == videoIdx:
			served, reason = transcodeVideoVerdict(tr, hdrOK)
			mode, inScope = ModeTranscode, true
		case i == audioIdx:
			served, mode, inScope = true, ModeTranscode, true
		case tr.Type == TrackVideo || tr.Type == TrackAudio:
			reason = ReasonNotSelected
		case i == burnIdx:
			served, burnIn, reason = burnVerdict(tr)
			mode, inScope = ModeTranscode, true
		case tr.Type == TrackSubtitle && capability.ImageBasedSubtitle(subtitleFormatOf(tr)):
			reason = ReasonSubtitleImageBased
		default:
			served, reason = trackVerdict(tr, t.Protocol, t.Packager, true)
			mode, inScope = ModeRemux, inSelection[i]
		}
		tv := TrackVerdict{Index: tr.Index, Served: served, Reason: reason, BurnIn: burnIn}
		if served {
			tv.Mode = mode
		}
		if inScope && !served {
			ok = false
		}
		verdict.Tracks = append(verdict.Tracks, tv)
	}
	verdict.OK = ok
	return verdict, nil
}

// errAudioAndVideoTranscode refuses a Target that asks for both transcodes: a
// video transcode already converts the selected audio.
var errAudioAndVideoTranscode = errors.New("vod: a target cannot set both Transcode and AudioTranscode")

// canServeAudioTranscode decides a Target with AudioTranscode set (backlog B7).
// The selected audio is converted (Mode transcode); video and subtitles follow
// the remux rules for the target, and the other audio tracks are not_selected,
// because the manifest carries only the converted rendition.
//
// A converted track is served only when this ffmpeg can decode its codec and
// write the requested one; otherwise it is refused as transcode_unavailable, so
// the caller sees a refusal and never an incompatible remux in its place.
func canServeAudioTranscode(info *MediaInfo, t Target, transcodeOn bool, ff *ffargs.Info) (Verdict, error) {
	if err := checkAudioTranscodeTarget(t); err != nil {
		return Verdict{}, err
	}
	audioIdx := pickTrack(info, TrackAudio, t.Audio)
	if audioIdx < 0 {
		return Verdict{}, errors.New("vod: audio transcode target needs an audio track to convert")
	}
	// Narrow the other tracks to the selection, as OnlySelected does; the
	// converted audio is decided below.
	narrow := t
	narrow.OnlySelected = true
	inSelection := selectedIndexes(info, narrow)

	verdict := Verdict{Mode: ModeTranscode, Tracks: make([]TrackVerdict, 0, len(info.Tracks))}
	hasVideo := false
	ok := true
	for i := range info.Tracks {
		tr := &info.Tracks[i]
		var (
			served bool
			reason Reason
			mode   Mode
		)
		switch {
		case i == audioIdx:
			mode = ModeTranscode
			switch {
			case !transcodeOn:
				reason = ReasonTranscodeUnavailable
			case !audioConvertInputs[tr.CodecName]:
				reason = ReasonCodecUnsupportedForTarget
			case ff != nil && !(ff.CanDecodeAudio(tr.CodecName) && ff.CanEncodeAudio(t.AudioTranscode.Codec)):
				reason = ReasonTranscodeUnavailable
			default:
				served = true
			}
		case tr.Type == TrackAudio:
			reason = ReasonNotSelected
		case tr.Type == TrackSubtitle && capability.ImageBasedSubtitle(subtitleFormatOf(tr)):
			reason = ReasonSubtitleImageBased
		default:
			served, reason = trackVerdict(tr, t.Protocol, t.Packager, true)
			mode = ModeRemux
		}
		if tr.Type == TrackVideo && served && inSelection[i] {
			hasVideo = true
		}
		tv := TrackVerdict{Index: tr.Index, Served: served, Reason: reason}
		if served {
			tv.Mode = mode
		}
		if (i == audioIdx || inSelection[i]) && !served {
			ok = false
		}
		verdict.Tracks = append(verdict.Tracks, tv)
	}
	verdict.OK = ok && hasVideo
	return verdict, nil
}

// checkAudioTranscodeTarget holds the input rules that need no MediaInfo, so
// Location and CanServe refuse the same Targets.
func checkAudioTranscodeTarget(t Target) error {
	if t.Transcode != nil {
		return errAudioAndVideoTranscode
	}
	if t.Protocol != ProtocolHLS || t.Packager != PackagerFMP4 {
		return fmt.Errorf("%w: audio transcode needs hls+fmp4, not %s+%s",
			ErrUnsupportedFormat, t.Protocol, t.Packager)
	}
	// The URL names the tracks, so the request must too: an un-tokened video or
	// audio would fall back to the default masks, which the -qa token clears.
	if t.Video == 0 || t.Audio == 0 {
		return errors.New("vod: audio transcode target needs Video and Audio track numbers")
	}
	if err := t.AudioTranscode.toSpec().Validate(); err != nil {
		return fmt.Errorf("vod: audio transcode target: %w", err)
	}
	return nil
}

// toSpec converts the public spec to the internal one that owns the rules and the
// URL token.
func (s *AudioTranscodeSpec) toSpec() spec.AudioSpec {
	return spec.AudioSpec{Codec: s.Codec, Channels: s.Channels, BitrateBPS: s.BitrateBPS}
}

// checkTranscodeTarget holds the input rules that need no MediaInfo, so Location
// and CanServe refuse the same Targets (plan §4.4 rules 2 and 3).
func checkTranscodeTarget(t Target) error {
	if t.Protocol != ProtocolHLS ||
		(t.Packager != PackagerMPEGTS && t.Packager != PackagerFMP4) {
		return fmt.Errorf("%w: transcode needs hls+mpegts or hls+fmp4, not %s+%s",
			ErrUnsupportedFormat, t.Protocol, t.Packager)
	}
	if t.Video == 0 {
		return errors.New("vod: transcode target needs a video track; audio 0 means no audio")
	}
	if err := t.Transcode.toSpec().Validate(); err != nil {
		return fmt.Errorf("vod: transcode target: %w", err)
	}
	if spec.FMP4Only(t.Transcode.VideoCodec) && t.Packager != PackagerFMP4 {
		return fmt.Errorf("%w: %s transcode needs hls+fmp4, not %s+%s",
			ErrUnsupportedFormat, t.Transcode.VideoCodec, t.Protocol, t.Packager)
	}
	return nil
}

// toSpec converts the public spec to the internal one that owns the rules and the
// URL token.
func (s *TranscodeSpec) toSpec() spec.Spec {
	return spec.Spec{
		VideoCodec:    s.VideoCodec,
		MaxHeight:     s.MaxHeight,
		MaxBitrateBPS: s.MaxBitrateBPS,
		BurnSubtitle:  s.BurnSubtitle,
	}
}

// transcodeVideoVerdict decides the selected video of a transcode. HDR is
// refused unless a tone-mapping chain passed the probe (hdrOK).
func transcodeVideoVerdict(tr *Track, hdrOK bool) (bool, Reason) {
	if !transcodeVideoInputs[tr.CodecName] {
		return false, ReasonCodecUnsupportedForTarget
	}
	if tr.Video != nil && tr.Video.HDR != "" && !hdrOK {
		return false, ReasonHDRUnsupported
	}
	return true, ""
}

// burnVerdict decides the burn-in subtitle: served and drawn into the picture
// when the format can be drawn, otherwise refused.
func burnVerdict(tr *Track) (served, burnIn bool, reason Reason) {
	if burnInFormats[subtitleFormatOf(tr)] {
		return true, true, ""
	}
	return false, false, ReasonBurnInUnsupported
}

// trackVerdict decides one track. hasAV is false for a subtitle-only asset,
// where the HLS master does not exist and the DASH MPD lists only text.
func trackVerdict(tr *Track, protocol Protocol, packager Packager, hasAV bool) (bool, Reason) {
	switch tr.Type {
	case TrackVideo, TrackAudio:
		if capability.Serves(string(protocol), string(packager), tr.CodecName) {
			return true, ""
		}
		return false, ReasonCodecUnsupportedForTarget
	case TrackSubtitle:
		format := subtitleFormatOf(tr)
		if capability.ImageBasedSubtitle(format) {
			return false, ReasonSubtitleImageBased
		}
		// A text format the engine can convert to WebVTT is served on every
		// target (tasks B1b/B1c: Matroska text and ISO BMFF mov_text).
		// Recognised but unconverted text codecs (TTML, CEA-608/708) are
		// refused for the target.
		if !capability.Serves(string(protocol), string(packager), format) {
			return false, ReasonCodecUnsupportedForTarget
		}
		if !hasAV && protocol == ProtocolHLS {
			// HLS has no master playlist for an asset without A/V: the
			// subtitle exists as side files, but no manifest for this
			// Target lists it.
			return false, ReasonSubtitleOnly
		}
		return true, ""
	}
	return false, ReasonContainerUnsupported
}

// subtitleFormatOf is the format name the capability table and the burn-in
// check use for a subtitle track.
func subtitleFormatOf(tr *Track) string {
	format := tr.SubtitleFormat
	if format == "" {
		format = tr.CodecName
	}
	// The container's own spelling for SRT is "subrip"; the capability
	// table uses the Probe/SubtitleFormat names.
	if format == "subrip" {
		format = "srt"
	}
	return format
}

// validateTrackNumber accepts 0 (default) or an existing per-type Number.
func validateTrackNumber(info *MediaInfo, typ TrackType, n int) error {
	if n < 0 {
		return fmt.Errorf("vod: target %s track %d is not a valid number", typ, n)
	}
	if n == 0 {
		return nil
	}
	for i := range info.Tracks {
		if info.Tracks[i].Type == typ && info.Tracks[i].Number == n {
			return nil
		}
	}
	return fmt.Errorf("vod: target %s track %d does not exist", typ, n)
}

// selectedIndexes returns the tracks the Target puts in scope. OnlySelected
// narrows the manifest to the chosen (or default) track of each type; without
// it every track stays listed, so all of them are in scope. A subtitle is in
// scope only when one is named: 0 means "no subtitle selected".
func selectedIndexes(info *MediaInfo, t Target) []bool {
	sel := make([]bool, len(info.Tracks))
	if !t.OnlySelected {
		for i := range sel {
			sel[i] = true
		}
		return sel
	}
	for _, pick := range []struct {
		typ TrackType
		n   int
	}{
		{TrackVideo, t.Video},
		{TrackAudio, t.Audio},
		{TrackSubtitle, t.Subtitle},
	} {
		if i := pickTrack(info, pick.typ, pick.n); i >= 0 {
			sel[i] = true
		}
	}
	return sel
}

// pickTrack returns the index of the Number-n track of typ, or the default
// (first track flagged Default, else the first of the type) when n is 0.
// Subtitles have no default: n == 0 selects none.
func pickTrack(info *MediaInfo, typ TrackType, n int) int {
	first := -1
	def := -1
	for i := range info.Tracks {
		tr := &info.Tracks[i]
		if tr.Type != typ {
			continue
		}
		if n > 0 && tr.Number == n {
			return i
		}
		if first < 0 {
			first = i
		}
		if def < 0 && tr.Default {
			def = i
		}
	}
	if n > 0 {
		return -1
	}
	if typ == TrackSubtitle {
		return -1
	}
	if def >= 0 {
		return def
	}
	return first
}
