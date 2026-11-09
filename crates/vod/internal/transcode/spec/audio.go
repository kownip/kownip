package spec

import (
	"fmt"
	"strconv"
	"strings"
)

// AudioSpec is a request to convert one audio track and leave the video alone
// (backlog B7). The video stays on the remux path; this names only the audio
// rendition. Like Spec it has exactly one URL and one cache key, but its token
// starts with "qa" so it can never be mistaken for a video transcode ("qh...").
type AudioSpec struct {
	Codec      string // "aac" or "eac3"
	Channels   int    // output channels, 1 to 6
	BitrateBPS uint64 // a multiple of 1000 in [32000, 1024000]
}

// audioCodecLetters is the codec letter in the token. Letters are reserved for
// the codecs listed here; ParseAudioToken refuses any other.
var audioCodecLetters = map[string]byte{"aac": 'a', "eac3": 'e'}

// Validate reports whether s can be run and named. AudioToken and
// ParseAudioToken rely on it: a value Validate rejects must not produce a URL.
func (s AudioSpec) Validate() error {
	if _, ok := audioCodecLetters[s.Codec]; !ok {
		return fmt.Errorf("spec: audio codec %q: want aac or eac3", s.Codec)
	}
	// Six covers 5.1. The channel count is explicit so one source and one
	// request name one stream; the media server decides how many to keep.
	if s.Channels < 1 || s.Channels > 6 {
		return fmt.Errorf("spec: audio channels %d: want 1 to 6", s.Channels)
	}
	// The token stores K = bps/1000, so a value that is not a whole number of
	// kbps would not round-trip.
	if s.BitrateBPS%1000 != 0 || s.BitrateBPS < 32_000 || s.BitrateBPS > 1_024_000 {
		return fmt.Errorf("spec: audio bitrate %d: want a multiple of 1000 in [32000, 1024000]", s.BitrateBPS)
	}
	return nil
}

// AudioToken returns the canonical URL token without the leading dash, for
// example "qaac6r384". It does not validate.
func (s AudioSpec) AudioToken() string {
	return fmt.Sprintf("qa%cc%dr%d", audioCodecLetters[s.Codec], s.Channels, s.BitrateBPS/1000)
}

// ParseAudioToken is the inverse of AudioToken. It takes the token without the
// leading dash and rejects anything that is not the canonical form of a valid
// spec: leading zeros, unknown codec letters, and values that fail Validate.
func ParseAudioToken(tok string) (AudioSpec, error) {
	if len(tok) < 3 || tok[0] != 'q' || tok[1] != 'a' {
		return AudioSpec{}, fmt.Errorf("spec: audio token %q: want qa<c>c<N>r<K>", tok)
	}
	var codec string
	for name, letter := range audioCodecLetters {
		if tok[2] == letter {
			codec = name
		}
	}
	if codec == "" {
		return AudioSpec{}, fmt.Errorf("spec: audio token %q: codec letter %c is not supported", tok, tok[2])
	}
	rest, ok := strings.CutPrefix(tok[3:], "c")
	if !ok {
		return AudioSpec{}, fmt.Errorf("spec: audio token %q: missing c", tok)
	}
	chPart, kPart, ok := strings.Cut(rest, "r")
	if !ok {
		return AudioSpec{}, fmt.Errorf("spec: audio token %q: missing r", tok)
	}
	ch, err := parseCanonical(chPart, strconv.IntSize)
	if err != nil {
		return AudioSpec{}, fmt.Errorf("spec: audio token %q: channels: %w", tok, err)
	}
	// 32 bits keeps k*1000 from wrapping uint64; Validate caps the real range.
	k, err := parseCanonical(kPart, 32)
	if err != nil {
		return AudioSpec{}, fmt.Errorf("spec: audio token %q: bitrate: %w", tok, err)
	}
	s := AudioSpec{Codec: codec, Channels: int(ch), BitrateBPS: k * 1000}
	if err := s.Validate(); err != nil {
		return AudioSpec{}, fmt.Errorf("spec: audio token %q: %w", tok, err)
	}
	return s, nil
}
