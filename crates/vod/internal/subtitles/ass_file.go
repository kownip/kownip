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

// assTailMs is the length given to a duration-less block that has no later
// block to end at (the last one in the track).
const assTailMs = 5000

// BuildASSFile returns a complete .ass document for an embedded ASS/SSA track.
// codecPrivate is the track's header (everything up to the events) and is
// copied verbatim, except that trailing line breaks are normalised to exactly
// one. Events are sorted by ReadOrder; ties keep block order. Event text is
// passed through unchanged, so override tags and \N survive. A block without a
// duration ends where the next block starts (see assEndMs).
func BuildASSFile(codecPrivate []byte, blocks []Block) []byte {
	type row struct {
		readOrder int64
		line      string
	}
	starts := make([]int64, len(blocks))
	for i, b := range blocks {
		starts[i] = b.StartMs
	}
	sort.Slice(starts, func(i, j int) bool { return starts[i] < starts[j] })

	var rows []row
	for _, b := range blocks {
		start, end := assTimestamp(b.StartMs), assTimestamp(assEndMs(b, starts))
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

// assEndMs is the block's end time. A block with a duration ends at StartMs +
// DurationMs. A block without one (zero, missing or negative; the Matroska
// reader cannot tell a missing BlockDuration from an explicit 0) ends at the
// first start in starts (sorted block starts) that is strictly later than its
// own, so a block sharing its start with another is skipped over. With no such
// start it lasts assTailMs. Ends are clamped to the int64 range.
//
// Accepted tradeoff: a duration-less sign that is overlapped by a later speech
// line is cut at the speech line's start.
func assEndMs(b Block, starts []int64) int64 {
	if b.DurationMs > 0 {
		return addMsClamped(b.StartMs, b.DurationMs)
	}
	i := sort.Search(len(starts), func(i int) bool { return starts[i] > b.StartMs })
	if i < len(starts) {
		return starts[i]
	}
	return addMsClamped(b.StartMs, assTailMs)
}

// addMsClamped returns ms + d for d > 0, clamped to math.MaxInt64.
func addMsClamped(ms, d int64) int64 {
	if ms > math.MaxInt64-d {
		return math.MaxInt64
	}
	return ms + d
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
