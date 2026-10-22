// Package capability is the one rule table behind Capabilities and CanServe:
// which codec_name can be carried by a (protocol, packager) target.
//
// The table transcribes the confirmed Packager mapping in docs/api.md §4 and
// audit §5.2. It is deliberately pure (no httpx, no media) so the HTTP handler
// and the public verdict can both be checked against the same data. The
// handler's own codec masks stay where they are for now (stage 5 must not
// change handler behaviour); this table is the contract the handler is expected
// to match, and capabilities_conformance_test.go measures the drift.
package capability

import "sort"

// Protocol is a streaming protocol a target asks for.
type Protocol string

const (
	ProtocolHLS  Protocol = "hls"
	ProtocolDASH Protocol = "dash"
)

// Packager is the segment container a target asks for.
type Packager string

const (
	PackagerMPEGTS Packager = "mpegts"
	PackagerFMP4   Packager = "fmp4"
	PackagerWebM   Packager = "webm"
)

// Target is the protocol/packager pair the table is keyed by.
type Target struct {
	Protocol Protocol
	Packager Packager
}

// SubtitleWebVTT is the one subtitle format every DASH target and the HLS
// master can carry (audit §5.2). It is a codec_name in MediaInfo terms.
const SubtitleWebVTT = "webvtt"

// Order of the target list is the order Entries renders (protocol then
// packager, each in the documented order). Entries additionally sorts by
// codec name, so the matrix is stable regardless of map iteration.
var targets = []Target{
	{ProtocolHLS, PackagerFMP4},
	{ProtocolHLS, PackagerMPEGTS},
	{ProtocolDASH, PackagerFMP4},
	{ProtocolDASH, PackagerWebM},
}

// table is the confirmed Packager mapping. Codec names are MediaInfo
// CodecName values (internal/codec.TrackName), lower case.
//
//	hls+fmp4   every codec in the HLS MP4 mask
//	hls+mpegts the TS mask minus HEVC: /hls/ is AUTO and silently emits fMP4
//	           for an HEVC first track, so mpegts cannot promise HEVC; FLAC is
//	           excluded for the same reason (task A1 made FLAC force fMP4;
//	           MPEG-TS cannot carry it, backlog G1/G4)
//	dash+fmp4  the DASH MP4 mask, aligned with the MPD writer's codecInfoFor
//	           (task A1 closed backlog G2/G3: MP3, DTS and FLAC audio are
//	           served as audio/mp4; FLAC uses the shared fLaC+dfLa entry)
//	dash+webm  the DASH WebM mask
//
// WebVTT and the embedded text subtitle formats are listed for every target:
// HLS serves subtitles as side-file renditions (WebVTT per segment) and DASH
// as a whole-file Representation, neither of which is tied to the A/V segment
// packager. SRT/ASS/SSA are Matroska input formats and mov_text is the ISO
// BMFF one (task B1c): the engine converts them to WebVTT, so a caller that
// probed a container subtitle gets a truthful verdict. Image-based formats and
// the recognised-but-unconverted MP4 text entries (webvtt-in-MP4, TTML, CEA)
// are never in the table.
var table = map[Target][]string{
	{ProtocolHLS, PackagerFMP4}: {
		"h264", "hevc", "av1", "aac", "ac3", "eac3", "mp3", "dts", "flac",
		SubtitleWebVTT, "srt", "ass", "ssa", "mov_text",
	},
	{ProtocolHLS, PackagerMPEGTS}: {
		"h264", "aac", "ac3", "eac3", "mp3", "dts",
		SubtitleWebVTT, "srt", "ass", "ssa", "mov_text",
	},
	{ProtocolDASH, PackagerFMP4}: {
		"h264", "hevc", "aac", "ac3", "eac3", "mp3", "dts", "flac",
		SubtitleWebVTT, "srt", "ass", "ssa", "mov_text",
	},
	{ProtocolDASH, PackagerWebM}: {
		"vp8", "vp9", "av1", "vorbis", "opus",
		SubtitleWebVTT, "srt", "ass", "ssa", "mov_text",
	},
}

// Targets returns the four supported protocol/packager pairs in the
// documented order. The slice is a copy; callers may modify it.
func Targets() []Target {
	return append([]Target(nil), targets...)
}

// Valid reports whether (protocol, packager) names a supported combination.
// hls+webm and dash+mpegts have no muxer and are not supported.
func Valid(protocol, packager string) bool {
	_, ok := table[Target{Protocol(protocol), Packager(packager)}]
	return ok
}

// Check reports whether the target is a supported combination and, if so,
// whether every named codec is in its table. An unsupported combination
// returns (false, false); the caller maps that to ErrUnsupportedFormat.
func Check(protocol, packager string, codecNames ...string) (supported, allServed bool) {
	allowed, ok := table[Target{Protocol(protocol), Packager(packager)}]
	if !ok {
		return false, false
	}
	for _, name := range codecNames {
		if !contains(allowed, name) {
			return true, false
		}
	}
	return true, true
}

// Serves reports whether one codec name is carried by the target. An
// unsupported combination serves nothing.
func Serves(protocol, packager, codecName string) bool {
	allowed, ok := table[Target{Protocol(protocol), Packager(packager)}]
	if !ok {
		return false
	}
	return contains(allowed, codecName)
}

// Entries returns the matrix as (target, codec) rows sorted by protocol,
// packager and codec name. It is the serialisable form behind
// vod.Capabilities().
func Entries() []Entry {
	var out []Entry
	for _, t := range targets {
		codecs := append([]string(nil), table[t]...)
		sort.Strings(codecs)
		for _, c := range codecs {
			out = append(out, Entry{Target: t, Codec: c})
		}
	}
	sort.Slice(out, func(i, j int) bool {
		a, b := out[i], out[j]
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

// Entry is one row of the capability matrix.
type Entry struct {
	Target Target
	Codec  string
}

// ImageBasedSubtitle reports whether a subtitle codec/format name is image
// based and therefore unservable by a remux. Text formats outside this set are
// refused as merely unsupported (ReasonCodecUnsupportedForTarget); these are
// refused as image based.
func ImageBasedSubtitle(name string) bool {
	switch name {
	case "pgs", "hdmv_pgs_subtitle", "dvdsub", "dvd_subtitle", "vobsub",
		"dvb_subtitle", "dvbsub", "xsub", "dvb_teletext":
		return true
	}
	return false
}

func contains(list []string, s string) bool {
	for _, v := range list {
		if v == s {
			return true
		}
	}
	return false
}
