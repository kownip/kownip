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

// names extracts the component names from a listing. Each listing has a legend
// above a line of dashes, and the entries follow it; the name is the second
// field of each entry (the flags are the first).
func names(listing string) map[string]bool {
	set := make(map[string]bool)
	inEntries := false
	for _, line := range strings.Split(listing, "\n") {
		if !inEntries {
			if strings.HasPrefix(strings.TrimSpace(line), "---") {
				inEntries = true
			}
			continue
		}
		fields := strings.Fields(line)
		if len(fields) >= 2 {
			set[fields[1]] = true
		}
	}
	return set
}
