package subtitles

// Container subtitle blocks -> WebVTT documents (task B1a).
//
// Matroska stores text subtitles as one block per cue whose payload is the
// format's own text: SRT carries bare text (the timing lives in the block
// header), ASS/SSA carry one "ReadOrder,Layer,..." event line, and S_TEXT/WEBVTT
// carries the cue payload itself. These converters turn such blocks into the
// same Doc the side-file reader produces (vtt.go), so SegmentBody and the
// whole-file builder work unchanged in phase B1b.
//
// Everything here is pure: no I/O, no panics on malformed input. A block whose
// payload cannot be understood is skipped, never fatal.

import (
	"sort"
	"strconv"
	"strings"
)

// Block is one container-level subtitle block: absolute media time in
// milliseconds plus the raw payload bytes the container stored for it.
// DurationMs is 0 when the container carried no block duration; the converters
// then fall back to the next block's start (+2 s for the last one), which is
// the design's rule for containers that omit it.
type Block struct {
	StartMs    int64
	DurationMs int64
	Data       []byte
}

// Extraction bounds (task B1a). A track whose blocks exceed either limit is
// not converted: the engine logs it and leaves the track without a Doc, so
// Probe still lists it but phase B1b will not serve it.
const (
	MaxCues     = 20000
	MaxCueBytes = 16 << 20
)

// DocHeader is the header every converted document carries. The design fixes
// it (the side-file reader keeps the source's own header instead).
const DocHeader = "WEBVTT\n\n"

// assNonBreak is the UTF-8 encoding of U+00A0, the ASS "\h" hard space.
const assNonBreak = "\u00a0"

// FromSRTBlocks converts S_TEXT/UTF8 blocks. The block payload is the cue
// text only: SRT tags that WebVTT knows (<i>, <b>, <u>) are kept, every other
// HTML tag (notably <font ...>) is dropped, braces-only ASS-isms such as
// {\an8} become a WebVTT cue setting (line:10%), and literal &, < and > are
// escaped.
func FromSRTBlocks(blocks []Block) *Doc {
	cues := make([]Cue, 0, len(blocks))
	for i, b := range blocks {
		text := normalizeNewlines(b.Data)
		payload, settings := srtCueText(text)
		payload = strings.Trim(payload, " \t\n")
		if payload == "" {
			continue
		}
		start := b.StartMs
		end := cueEnd(b, nextStart(blocks, i))
		if end <= start {
			continue
		}
		cues = append(cues, Cue{StartMs: start, EndMs: end, Tail: cueTail(settings, payload)})
	}
	return buildDoc(cues)
}

// FromASSBlocks converts S_TEXT/ASS and S_TEXT/SSA blocks. Both carry events
// as "ReadOrder,Layer|Marked,Style,Name,MarginL,MarginR,MarginV,Effect,Text",
// so one parser serves both. The Text field is the payload: \N and \n become
// newlines, \h a non-breaking space, inline {\i1}..{\i0} / {\b..} / {\u..}
// overrides become the matching WebVTT tags, {\an8} becomes line:10%, and
// every other override block is discarded. Comment lines are dropped, events
// are ordered by start then ReadOrder and duplicate ReadOrders collapse.
func FromASSBlocks(blocks []Block) *Doc {
	var events []assEvent
	for _, b := range blocks {
		for _, line := range assLines(b.Data) {
			ev, ok := parseASSEvent(line)
			if !ok {
				continue
			}
			if strings.TrimSpace(ev.text) == "" {
				continue // Effect-only / karaoke clutter
			}
			ev.start, ev.duration = b.StartMs, b.DurationMs
			events = append(events, ev)
		}
	}
	sort.SliceStable(events, func(i, j int) bool {
		if events[i].start != events[j].start {
			return events[i].start < events[j].start
		}
		return events[i].readOrder < events[j].readOrder
	})
	seen := make(map[int64]bool, len(events))
	cues := make([]Cue, 0, len(events))
	for i, ev := range events {
		if ev.readOrder != 0 {
			if seen[ev.readOrder] {
				continue
			}
			seen[ev.readOrder] = true
		}
		payload, settings := assCueText(ev.text)
		payload = strings.Trim(payload, " \t\n")
		if payload == "" {
			continue
		}
		var next int64
		if i+1 < len(events) {
			next = events[i+1].start
		}
		end := cueEnd(Block{StartMs: ev.start, DurationMs: ev.duration}, next)
		if end <= ev.start {
			continue
		}
		cues = append(cues, Cue{StartMs: ev.start, EndMs: end, Tail: cueTail(settings, payload)})
	}
	return buildDoc(cues)
}

// FromWebVTTBlocks converts S_TEXT/WEBVTT blocks. MKV stores the cue payload
// (no timing line) and settings in BlockAdditions, which the design says to
// ignore, so the payload passes through with only newline and BOM
// normalisation. A "WEBVTT" header line, which some muxers prepend to the
// first block, is dropped.
func FromWebVTTBlocks(blocks []Block) *Doc {
	cues := make([]Cue, 0, len(blocks))
	for i, b := range blocks {
		payload := normalizeNewlines(b.Data)
		payload = stripVTTHeader(payload)
		payload = strings.Trim(payload, "\n")
		if strings.TrimSpace(payload) == "" {
			continue
		}
		start := b.StartMs
		end := cueEnd(b, nextStart(blocks, i))
		if end <= start {
			continue
		}
		cues = append(cues, Cue{StartMs: start, EndMs: end, Tail: "\n" + payload + "\n\n"})
	}
	return buildDoc(cues)
}

// FromMovTextBlocks converts 3GPP timed text (mp4 sample entry "tx3g", the
// format ffmpeg calls mov_text), task B1c. Each sample is a 2-byte big-endian
// text length followed by UTF-8 text and, optionally, modifier atoms (styl,
// hlit, tbox) that carry styling. Styling is not converted: the atoms are
// ignored and only the text is served. A zero-length sample is a cue gap, and
// an empty text is skipped, exactly like an empty SRT cue.
//
// A sample whose declared length runs past its payload is malformed: it is
// skipped rather than reading the modifier atoms as text, and never panics.
// The text is escaped the way WebVTT requires (&, <, >), because tx3g text is
// plain (its styling lives in the atoms, not in tags).
func FromMovTextBlocks(blocks []Block) *Doc {
	escape := strings.NewReplacer("&", "&amp;", "<", "&lt;", ">", "&gt;")
	cues := make([]Cue, 0, len(blocks))
	for i, b := range blocks {
		text, ok := movTextPayload(b.Data)
		if !ok {
			continue
		}
		payload := strings.Trim(escape.Replace(text), " \t\n")
		if payload == "" {
			continue
		}
		start := b.StartMs
		end := cueEnd(b, nextStart(blocks, i))
		if end <= start {
			continue
		}
		cues = append(cues, Cue{StartMs: start, EndMs: end, Tail: cueTail("", payload)})
	}
	return buildDoc(cues)
}

// movTextPayload returns the text of one tx3g sample. Empty and malformed
// (too short, truncated) samples report ok=false.
func movTextPayload(data []byte) (string, bool) {
	if len(data) < 2 {
		return "", false
	}
	length := int(data[0])<<8 | int(data[1])
	if length == 0 || length > len(data)-2 {
		return "", false
	}
	return normalizeNewlines(data[2 : 2+length]), true
}

// nextStart returns the next block's start time, or 0 at the end.
func nextStart(blocks []Block, i int) int64 {
	if i+1 < len(blocks) {
		return blocks[i+1].StartMs
	}
	return 0
}

// cueEnd applies the design's duration fallback: the container's BlockDuration,
// else the next block's start, else 2 s.
func cueEnd(b Block, next int64) int64 {
	if b.DurationMs > 0 {
		return b.StartMs + b.DurationMs
	}
	if next > b.StartMs {
		return next
	}
	return b.StartMs + 2000
}

// cueTail renders the bytes SegmentBody appends after the end timestamp:
// optional settings on the timing line, then the payload and the blank line
// that terminates the cue.
func cueTail(settings, payload string) string {
	if settings != "" {
		return " " + settings + "\n" + payload + "\n\n"
	}
	return "\n" + payload + "\n\n"
}

func buildDoc(cues []Cue) *Doc {
	doc := &Doc{Header: DocHeader, Cues: cues}
	for _, c := range cues {
		if c.EndMs > 0 && uint64(c.EndMs) > doc.DurationMs {
			doc.DurationMs = uint64(c.EndMs)
		}
	}
	return doc
}

// normalizeNewlines strips a UTF-8 BOM and canonicalises line endings.
func normalizeNewlines(data []byte) string {
	s := strings.TrimPrefix(string(data), "\ufeff")
	s = strings.ReplaceAll(s, "\r\n", "\n")
	return strings.ReplaceAll(s, "\r", "\n")
}

// stripVTTHeader removes a leading "WEBVTT" header line and the blank line
// that terminates it, when a muxer echoed the file header into the block.
func stripVTTHeader(s string) string {
	if !strings.HasPrefix(s, "WEBVTT") {
		return s
	}
	rest := s[len("WEBVTT"):]
	if rest != "" && rest[0] != '\n' && rest[0] != ' ' && rest[0] != '\t' {
		return s // "WEBVTTX" is payload, not a header
	}
	if nl := strings.IndexByte(rest, '\n'); nl >= 0 {
		return strings.TrimLeft(rest[nl+1:], "\n")
	}
	return ""
}

// srtCueText maps SRT inline markup to WebVTT. It returns the payload and an
// optional cue setting (only {\an8} maps: top-centre -> line:10%).
func srtCueText(raw string) (payload, settings string) {
	var out strings.Builder
	for i := 0; i < len(raw); {
		switch c := raw[i]; c {
		case '{':
			if j := strings.IndexByte(raw[i:], '}'); j >= 0 {
				if strings.Contains(raw[i+1:i+j], `\an8`) {
					settings = "line:10%"
				}
				i += j + 1
				continue
			}
			out.WriteByte(c)
			i++
		case '<':
			if j := strings.IndexByte(raw[i:], '>'); j >= 0 {
				if allowedVTTTag(raw[i+1 : i+j]) {
					out.WriteString(raw[i : i+j+1])
				}
				i += j + 1
				continue
			}
			out.WriteString("&lt;")
			i++
		case '&':
			out.WriteString("&amp;")
			i++
		case '>':
			out.WriteString("&gt;")
			i++
		default:
			out.WriteByte(c)
			i++
		}
	}
	return out.String(), settings
}

// allowedVTTTag reports whether an SRT tag is one WebVTT keeps.
func allowedVTTTag(tag string) bool {
	fields := strings.Fields(strings.TrimSpace(tag))
	if len(fields) == 0 {
		return false
	}
	switch strings.ToLower(fields[0]) {
	case "i", "/i", "b", "/b", "u", "/u":
		return true
	}
	return false
}

// assEvent is one dialogue event parsed from a block payload.
type assEvent struct {
	start     int64
	duration  int64
	readOrder int64
	text      string
}

// assLines splits one block payload into event lines.
func assLines(data []byte) []string {
	lines := strings.Split(normalizeNewlines(data), "\n")
	out := make([]string, 0, len(lines))
	for _, line := range lines {
		line = strings.TrimSuffix(line, "\r")
		if line == "" {
			continue
		}
		out = append(out, line)
	}
	return out
}

// parseASSEvent parses one ASS/SSA event line. MKV packets normally hold the
// fields without the "Dialogue:" prefix; a prefixed line is accepted too.
// Lines that are comments or carry fewer than the nine leading fields are
// skipped.
func parseASSEvent(line string) (ev assEvent, ok bool) {
	fields, ok := splitASSEvent(line)
	if !ok {
		return ev, false
	}
	ev.readOrder = parseReadOrder(fields[0])
	ev.text = fields[8]
	return ev, true
}

// splitASSEvent returns the nine leading fields of one event line (the last one
// holds the rest of the line, commas included). Comments and short lines report
// ok=false.
func splitASSEvent(line string) (fields []string, ok bool) {
	if strings.HasPrefix(line, "Comment:") {
		return nil, false
	}
	if strings.HasPrefix(line, "Dialogue:") {
		line = strings.TrimLeft(line[len("Dialogue:"):], " \t")
	}
	fields = strings.SplitN(line, ",", 9)
	return fields, len(fields) == 9
}

// parseReadOrder reads the ReadOrder field; anything unparsable reads as 0.
func parseReadOrder(field string) int64 {
	n, _ := strconv.ParseInt(strings.TrimSpace(field), 10, 64)
	return n
}

// assCueText converts ASS override markup and control sequences to WebVTT.
func assCueText(raw string) (payload, settings string) {
	var out strings.Builder
	for i := 0; i < len(raw); {
		switch c := raw[i]; c {
		case '{':
			j := strings.IndexByte(raw[i:], '}')
			if j < 0 {
				i = len(raw)
				continue
			}
			for _, tag := range strings.Split(raw[i+1:i+j], `\`)[1:] {
				switch strings.ToLower(strings.TrimSpace(tag)) {
				case "i1", "i":
					out.WriteString("<i>")
				case "i0":
					out.WriteString("</i>")
				case "b1", "b":
					out.WriteString("<b>")
				case "b0":
					out.WriteString("</b>")
				case "u1", "u":
					out.WriteString("<u>")
				case "u0":
					out.WriteString("</u>")
				case "an8":
					settings = "line:10%"
				}
			}
			i += j + 1
		case '\\':
			if i+1 < len(raw) {
				switch raw[i+1] {
				case 'N', 'n':
					out.WriteByte('\n')
					i += 2
					continue
				case 'h':
					out.WriteString(assNonBreak)
					i += 2
					continue
				}
			}
			out.WriteByte(c)
			i++
		case '&':
			out.WriteString("&amp;")
			i++
		case '<':
			out.WriteString("&lt;")
			i++
		case '>':
			out.WriteString("&gt;")
			i++
		default:
			out.WriteByte(c)
			i++
		}
	}
	return out.String(), settings
}
