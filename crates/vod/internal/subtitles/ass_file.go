package subtitles

// Container subtitle blocks -> complete ASS file (task B4a, part 1).
//
// An embedded ASS/SSA track stores its header once, in CodecPrivate, and each
// event as one block holding "ReadOrder,Layer,Style,Name,MarginL,MarginR,
// MarginV,Effect,Text" with no timing. BuildASSFile rebuilds the .ass file a
// player would have read from the side file: the header verbatim, then one
// "Dialogue:" line per event, timed from the block and ordered by ReadOrder.
//
// Like the converters in convert.go this is pure: no I/O, no panics, and a
// malformed block is skipped rather than fatal.

import (
	"fmt"
	"math"
	"sort"
	"strings"
)

// defaultASSHeader stands in when the track carries no CodecPrivate. It is the
// smallest header that parses: a script type, one Default style and the
// standard Events format line. It ends with the single newline the events
// follow.
const defaultASSHeader = "[Script Info]\n" +
	"ScriptType: v4.00+\n" +
	"\n" +
	"[V4+ Styles]\n" +
	"Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n" +
	"Style: Default,Arial,20,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,0,2,10,10,10,1\n" +
	"\n" +
	"[Events]\n" +
	"Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"

// BuildASSFile returns a complete .ass document for an embedded ASS/SSA track.
// codecPrivate is the track's header (everything up to the events) and is
// copied verbatim, except that trailing line breaks are normalised to exactly
// one. Events are sorted by ReadOrder; ties keep block order. Event text is
// passed through unchanged, so override tags and \N survive.
func BuildASSFile(codecPrivate []byte, blocks []Block) []byte {
	type row struct {
		readOrder int64
		line      string
	}
	var rows []row
	for _, b := range blocks {
		start, end := assTimestamp(b.StartMs), assTimestamp(assEndMs(b))
		for _, line := range assLines(b.Data) {
			fields, ok := splitASSEvent(line)
			if !ok {
				continue
			}
			// fields[1] is Layer; fields[2:] (Style .. Text) keep their commas.
			dialogue := "Dialogue: " + fields[1] + "," + start + "," + end + "," + strings.Join(fields[2:], ",")
			rows = append(rows, row{parseReadOrder(fields[0]), dialogue})
		}
	}
	sort.SliceStable(rows, func(i, j int) bool {
		return rows[i].readOrder < rows[j].readOrder
	})

	var out strings.Builder
	out.WriteString(assHeader(codecPrivate))
	for _, r := range rows {
		out.WriteString(r.line)
		out.WriteByte('\n')
	}
	return []byte(out.String())
}

// assHeader returns the header that precedes the events: the CodecPrivate bytes
// with trailing CR/LF removed and one "\n" added, or the default header when
// CodecPrivate is empty or whitespace.
func assHeader(codecPrivate []byte) string {
	if strings.TrimSpace(string(codecPrivate)) == "" {
		return defaultASSHeader
	}
	return strings.TrimRight(string(codecPrivate), "\r\n") + "\n"
}

// assEndMs is the block's end time: StartMs plus DurationMs, clamped to the
// int64 range. A negative duration counts as zero.
func assEndMs(b Block) int64 {
	if b.DurationMs <= 0 {
		return b.StartMs
	}
	if b.StartMs > math.MaxInt64-b.DurationMs {
		return math.MaxInt64
	}
	return b.StartMs + b.DurationMs
}

// assTimestamp formats milliseconds as ASS H:MM:SS.cc. Centiseconds are rounded
// down, hours are not capped at one digit, and negative times clamp to zero.
func assTimestamp(ms int64) string {
	if ms < 0 {
		ms = 0
	}
	cs := ms / 10
	return fmt.Sprintf("%d:%02d:%02d.%02d", cs/360000, cs/6000%60, cs/100%60, cs%100)
}
