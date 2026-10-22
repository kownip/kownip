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
// the mapping's answer, not the handler's. capabilities_conformance_test.go
// records those cells as known gaps and fails once the handler catches up.

import (
	"errors"
	"fmt"
	"sort"

	"github.com/kownip/vod/internal/capability"
)

// CapabilitiesVersion is bumped whenever the matrix changes. It is not the
// build version: a client caches the matrix against this number.
//
// 2 (task A1): dash+fmp4 gained MP3, DTS and FLAC (backlog G2/G3 closed).
// 3 (task B1b): every target gained the embedded text subtitle formats
// srt/ass/ssa, which are served as WebVTT renditions.
// 4 (task B1c): every target gained mov_text (ISO BMFF tx3g), also served as
// a WebVTT rendition.
const CapabilitiesVersion = 4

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
	sort.SliceStable(out.Entries, func(i, j int) bool {
		a, b := out.Entries[i], out.Entries[j]
		if a.Target.Protocol != b.Target.Protocol {
			return a.Target.Protocol < b.Target.Protocol
		}
		if a.Target.Packager != b.Target.Packager {
			return a.Target.Packager < b.Target.Packager
		}
		return a.Codec < b.Codec
	})
	return out
}

// CanServe reports whether t can serve info, with one TrackVerdict per
// MediaInfo track. Mode is always ModeRemux (transcoding does not exist).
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
func CanServe(info *MediaInfo, t Target) (Verdict, error) {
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
		verdict.Tracks = append(verdict.Tracks, TrackVerdict{
			Index:  tr.Index,
			Served: ok,
			Reason: reason,
		})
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
		format := tr.SubtitleFormat
		if format == "" {
			format = tr.CodecName
		}
		// The container's own spelling for SRT is "subrip"; the capability
		// table uses the Probe/SubtitleFormat names.
		if format == "subrip" {
			format = "srt"
		}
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
