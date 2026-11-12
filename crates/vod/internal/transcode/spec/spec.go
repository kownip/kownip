// Package spec describes one transcode request: the output video codec, the
// height and bitrate caps, and the image subtitle burned into the picture. It
// also owns the URL token that names a request (qh720r3000b1), so that one
// spec has exactly one URL and one cache key.
//
// Why it is pure: the HTTP router, the master and index builders, and the
// session manager all need the same canonical form and the same geometry, and
// none of them should have to reimplement it.
package spec

import (
	"fmt"
	"strconv"
	"strings"
)

// BaseOffsetMS is added to every output timestamp (plan D4, 10 s at 90 kHz is
// 900000 ticks). It keeps DTS non-negative, so a run restarted at segment K
// produces the same PTS as a run started at 0 and the two splice.
const BaseOffsetMS = 10000

// Spec is a transcode request. The zero value is not valid: VideoCodec must be
// set.
type Spec struct {
	VideoCodec    string // "h264", or "hevc" and "av1" (hardware encoders, fMP4 only; backlog B8 P7)
	MaxHeight     int    // 0 keeps the source height
	MaxBitrateBPS uint64 // 0 picks DefaultBitrate for the output height
	BurnSubtitle  int    // Track.Number of an image subtitle; 0 burns nothing
}

// Validate reports whether s can be run and named. Token and ParseToken rely on
// it: a value that Validate rejects must not produce a URL.
func (s Spec) Validate() error {
	if _, ok := codecLetter(s.VideoCodec); !ok {
		return fmt.Errorf("spec: video codec %q: want h264, hevc or av1", s.VideoCodec)
	}
	// Even, because the scaler and the 4:2:0 chroma planes need it. The bounds
	// are the ones in plan §4.1.
	if s.MaxHeight != 0 && (s.MaxHeight%2 != 0 || s.MaxHeight < 144 || s.MaxHeight > 4320) {
		return fmt.Errorf("spec: max height %d: want 0 or an even value in [144, 4320]", s.MaxHeight)
	}
	// The token stores K = bps/1000, so a value that is not a whole number of
	// kbps would not round-trip. Plan §4.1 bounds: [100 kbps, 100 Mbps].
	if s.MaxBitrateBPS != 0 &&
		(s.MaxBitrateBPS%1000 != 0 || s.MaxBitrateBPS < 100_000 || s.MaxBitrateBPS > 100_000_000) {
		return fmt.Errorf("spec: max bitrate %d: want 0 or a multiple of 1000 in [100000, 100000000]", s.MaxBitrateBPS)
	}
	if s.BurnSubtitle < 0 {
		return fmt.Errorf("spec: burn subtitle %d: want 0 or a track number", s.BurnSubtitle)
	}
	return nil
}

// codecLetter is the letter after q in the token: h for h264 (so every v1 URL
// is unchanged), x for hevc and a for av1.
func codecLetter(c string) (byte, bool) {
	switch c {
	case "h264":
		return 'h', true
	case "hevc":
		return 'x', true
	case "av1":
		return 'a', true
	}
	return 0, false
}

func codecOfLetter(b byte) (string, bool) {
	switch b {
	case 'h':
		return "h264", true
	case 'x':
		return "hevc", true
	case 'a':
		return "av1", true
	}
	return "", false
}

// FMP4Only reports whether the codec can only be delivered in fMP4 segments:
// HEVC and AV1 in MPEG-TS are not what players expect.
func FMP4Only(codec string) bool { return codec != "h264" }

// Token returns the canonical URL token without the leading dash, for example
// "qh720r3000" or "qh1080r0b1". It does not validate; ParseToken rejects what
// Validate rejects.
func (s Spec) Token() string {
	l, _ := codecLetter(s.VideoCodec) // Validate guards the value
	tok := fmt.Sprintf("q%c%dr%d", l, s.MaxHeight, s.MaxBitrateBPS/1000)
	if s.BurnSubtitle != 0 {
		tok += "b" + strconv.Itoa(s.BurnSubtitle)
	}
	return tok
}

// ParseToken is the inverse of Token. It takes the token without the leading
// dash and rejects anything that is not the canonical form of a valid spec:
// leading zeros, b0, unknown codec letters, and values that fail Validate.
func ParseToken(tok string) (Spec, error) {
	if len(tok) < 2 || tok[0] != 'q' {
		return Spec{}, fmt.Errorf("spec: token %q: want q<c><H>r<K>[b<B>]", tok)
	}
	codec, ok := codecOfLetter(tok[1])
	if !ok {
		return Spec{}, fmt.Errorf("spec: token %q: codec letter %c is not supported", tok, tok[1])
	}
	hPart, rest, ok := strings.Cut(tok[2:], "r")
	if !ok {
		return Spec{}, fmt.Errorf("spec: token %q: missing r", tok)
	}
	h, err := parseCanonical(hPart, strconv.IntSize)
	if err != nil {
		return Spec{}, fmt.Errorf("spec: token %q: height: %w", tok, err)
	}
	kPart, bPart, hasB := strings.Cut(rest, "b")
	// 32 bits keeps k*1000 from wrapping uint64; Validate caps the real range.
	k, err := parseCanonical(kPart, 32)
	if err != nil {
		return Spec{}, fmt.Errorf("spec: token %q: bitrate: %w", tok, err)
	}
	s := Spec{VideoCodec: codec, MaxHeight: int(h), MaxBitrateBPS: k * 1000}
	if hasB {
		b, err := parseCanonical(bPart, strconv.IntSize)
		if err != nil {
			return Spec{}, fmt.Errorf("spec: token %q: burn subtitle: %w", tok, err)
		}
		// b0 would be a second spelling of "no burn-in", which breaks one spec,
		// one URL. Omitting b is the only way to say it.
		if b == 0 {
			return Spec{}, fmt.Errorf("spec: token %q: b0 is not canonical; omit b", tok)
		}
		s.BurnSubtitle = int(b)
	}
	if err := s.Validate(); err != nil {
		return Spec{}, fmt.Errorf("spec: token %q: %w", tok, err)
	}
	return s, nil
}

// parseCanonical reads an unsigned decimal with no sign, no separators and no
// leading zeros (except "0" itself). strconv.ParseUint already rejects signs
// and underscores, and bits makes it fail on overflow of the target type.
func parseCanonical(s string, bits int) (uint64, error) {
	if s == "" {
		return 0, fmt.Errorf("empty number")
	}
	if len(s) > 1 && s[0] == '0' {
		return 0, fmt.Errorf("%q has a leading zero", s)
	}
	return strconv.ParseUint(s, 10, bits)
}

// OutputSize returns the output frame size for a source of srcW x srcH capped
// at maxH (0 means no cap). vod never upscales. The width is rounded to the
// nearest even number, which is what ffmpeg's scale=-2 produces; the rounding
// is written out here so that RESOLUTION in the master matches the frames.
func OutputSize(srcW, srcH, maxH int) (w, h int) {
	h = srcH
	if maxH > 0 && maxH < srcH {
		h = maxH
	}
	// round(srcW*h/srcH / 2), with integer arithmetic only: floor((x + 1) / 2)
	// for x = srcW*h/srcH is floor((srcW*h + srcH) / (2*srcH)).
	w = 2 * ((srcW*h + srcH) / (2 * srcH))
	return w, h
}

// Level returns the H.264 level for output height h. Level 4.1 covers frames up
// to 1088 lines (the 1080p range); above that the frame size needs 5.1 (plan §6).
func Level(h int) string {
	if h <= 1088 {
		return "4.1"
	}
	return "5.1"
}

// CodecsAttr returns the RFC 6381 CODECS value for the video of codec and
// output height h and, when audio is true, the AAC-LC audio. H.264 is High
// (0x64) at level 4.1 (0x29) or 5.1 (0x33). HEVC is Main (profile 1) at level
// 4.1 (L123) or 5.1 (L153), written with the hvc1 tag the encoder profile
// sets. AV1 is Main profile 8-bit at level 4.1 (index 08) or 5.1 (index 13).
func CodecsAttr(codec string, h int, audio bool) string {
	big := Level(h) == "5.1"
	var v string
	switch codec {
	case "hevc":
		v = "hvc1.1.6.L123.B0"
		if big {
			v = "hvc1.1.6.L153.B0"
		}
	case "av1":
		v = "av01.0.08M.08"
		if big {
			v = "av01.0.13M.08"
		}
	default:
		v = "avc1.640029"
		if big {
			v = "avc1.640033"
		}
	}
	if audio {
		v += ",mp4a.40.2"
	}
	return v
}

// DefaultBitrate returns the video bitrate in bits per second used when
// MaxBitrateBPS is 0, by output height (plan §4.1).
func DefaultBitrate(h int) uint64 {
	switch {
	case h <= 480:
		return 1_500_000
	case h <= 720:
		return 4_000_000
	case h <= 1080:
		return 8_000_000
	default:
		return 20_000_000
	}
}
