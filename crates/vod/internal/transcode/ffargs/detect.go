package ffargs

import (
	"context"
	"fmt"
	"os/exec"
	"strings"
	"time"
)

// Info is what the installed ffmpeg reports about itself. Names are the
// encoder, decoder and filter names exactly as ffmpeg prints them.
type Info struct {
	Version  string          // first line of -version
	Encoders map[string]bool // names from -encoders
	Decoders map[string]bool
	Filters  map[string]bool
}

// detectTimeout bounds all four probes together. A binary that hangs at
// startup must not hang the server's New.
const detectTimeout = 5 * time.Second

// Detect runs ffmpeg's listing commands and returns what it supports. It
// fails when the binary cannot be run; a missing encoder is reported by Require,
// not here, so that a caller can show the full picture.
func Detect(ctx context.Context, ffmpeg string) (Info, error) {
	ctx, cancel := context.WithTimeout(ctx, detectTimeout)
	defer cancel()

	version, err := output(ctx, ffmpeg, "-version")
	if err != nil {
		return Info{}, err
	}
	encoders, err := output(ctx, ffmpeg, "-encoders")
	if err != nil {
		return Info{}, err
	}
	decoders, err := output(ctx, ffmpeg, "-decoders")
	if err != nil {
		return Info{}, err
	}
	filters, err := output(ctx, ffmpeg, "-filters")
	if err != nil {
		return Info{}, err
	}

	info := Info{
		Version:  firstLine(version),
		Encoders: names(encoders),
		Decoders: names(decoders),
		Filters:  names(filters),
	}
	return info, nil
}

// Require reports an error naming every component the transcoder needs and the
// installed ffmpeg lacks: libx264 and aac for encoding, and scale, overlay and
// format for the filter graph (plan D10).
func (i Info) Require() error {
	var missing []string
	for _, e := range []string{"libx264", "aac"} {
		if !i.Encoders[e] {
			missing = append(missing, "encoder "+e)
		}
	}
	for _, f := range []string{"scale", "overlay", "format"} {
		if !i.Filters[f] {
			missing = append(missing, "filter "+f)
		}
	}
	if len(missing) > 0 {
		return fmt.Errorf("ffargs: ffmpeg lacks %s", strings.Join(missing, ", "))
	}
	return nil
}

// audioDecoders maps a container codec name to the ffmpeg decoder names that
// can read it. Most share the codec's name; DTS is "dca" in ffmpeg, and several
// codecs have a float or external-library twin.
var audioDecoders = map[string][]string{
	"aac":    {"aac", "aac_fixed"},
	"ac3":    {"ac3", "ac3_fixed"},
	"eac3":   {"eac3"},
	"dts":    {"dca"},
	"truehd": {"truehd"},
	"opus":   {"opus", "libopus"},
	"vorbis": {"vorbis", "libvorbis"},
	"mp3":    {"mp3", "mp3float"},
	"mp2":    {"mp2", "mp2float"},
	// "pcm" stands for every PCM flavour (the parser does not model the sample
	// format); any common one proves the build has the family.
	"pcm": {"pcm_s16le", "pcm_s24le", "pcm_s32le", "pcm_f32le"},
}

// CanDecodeAudio reports whether the installed ffmpeg has a decoder for the
// container audio codec name (for example "eac3", "dts"). A codec this table
// does not list is looked up under its own name, which is right for flac, alac
// and the pcm family.
func (i Info) CanDecodeAudio(codec string) bool {
	names, ok := audioDecoders[codec]
	if !ok {
		names = []string{codec}
	}
	for _, n := range names {
		if i.Decoders[n] {
			return true
		}
	}
	return false
}

// CanEncodeAudio reports whether the installed ffmpeg has the encoder an
// AudioSpec codec ("aac" or "eac3") is written with.
func (i Info) CanEncodeAudio(codec string) bool {
	return i.Encoders[codec]
}

func output(ctx context.Context, ffmpeg string, arg string) (string, error) {
	out, err := exec.CommandContext(ctx, ffmpeg, "-hide_banner", arg).Output()
	if err != nil {
		return "", fmt.Errorf("ffargs: %s %s: %w", ffmpeg, arg, err)
	}
	return string(out), nil
}

func firstLine(s string) string {
	line, _, _ := strings.Cut(s, "\n")
	return strings.TrimSpace(line)
}

// names extracts the component names from a listing. An entry is a flags field
// of capital letters, dots and bars, then the name. The legend above the entries
// has "=" in the second field, and some builds (Debian's ffmpeg 7.1 filter list)
// print no line of dashes between the legend and the entries, so the shape of the
// line, not a separator, decides.
func names(listing string) map[string]bool {
	set := make(map[string]bool)
	for _, line := range strings.Split(listing, "\n") {
		fields := strings.Fields(line)
		if len(fields) < 2 || fields[1] == "=" || !isFlags(fields[0]) {
			continue
		}
		set[fields[1]] = true
	}
	return set
}

// isFlags reports whether f is a capability flags field such as "V....D" or
// "T.C".
func isFlags(f string) bool {
	if len(f) < 2 {
		return false
	}
	for _, r := range f {
		if (r < 'A' || r > 'Z') && r != '.' && r != '|' {
			return false
		}
	}
	return true
}
