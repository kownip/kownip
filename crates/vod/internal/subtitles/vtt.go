// Package subtitles is the WebVTT side-file asset path (workstream T9).
//
// Ports vod/subtitle/webvtt_format.c + webvtt_format_template.h (the reader:
// identification, cue walk, lenient timestamp parsing, duration estimate) and
// vod/subtitle/webvtt_builder.c (the per-segment and whole-file bodies).
//
// The reference models a .vtt source as a one-track subtitle asset: cue start
// is the frame DTS, cue end - start is pts_delay, and each frame's duration is
// the gap to the next cue start (webvtt_parse_frames,
// reference/nginx-vod-module/vod/subtitle/webvtt_format.c:732-742). HLS
// segments carry the cues intersecting their 4 s window with absolute,
// canonical timestamps; DASH serves the whole file verbatim.
package subtitles

import (
	"bytes"
	"fmt"
	"strings"

	"github.com/kownip/vod/internal/media"
)

// Timescale ports WEBVTT_TIMESCALE (vod/subtitle/webvtt_builder.h:8): cue
// times are milliseconds, and both the HLS vtt segment request and the DASH
// webvtt file request run at this timescale.
const Timescale = 1000

// MinSegmentSize ports WEBVTT_MIN_SEGMENT_SIZE (vod/subtitle/webvtt_builder.c:11):
// iOS11 does not play when the first vtt segment is smaller than 10 bytes,
// so short bodies are padded with newlines.
const MinSegmentSize = 10

// BaseOffsetTicks is the output timestamp offset of a transcoded stream in
// 90 kHz ticks: 10 s (plan D4, spec.BaseOffsetMS * 90). A WebVTT rendition of a
// transcoded stream maps its cues onto the encoder's timeline with it, because
// ffmpeg writes every segment's PTS with that constant offset.
const BaseOffsetTicks = 900000

// SegmentOptions are the per-request builder options. The zero value is the
// remux path: the source header is copied verbatim and the served bytes are
// exactly what the reference emits.
type SegmentOptions struct {
	// MPEGTSOffset, when non-zero, is the MPEGTS value of the segment's
	// X-TIMESTAMP-MAP header in 90 kHz ticks: 0 keeps the source header
	// (remux), BaseOffsetTicks aligns the cues with a transcoded stream
	// (plan D4).
	MPEGTSOffset uint64
}

// timestampMapHeader is the header the builder emits only when base_time > 0
// (vod/subtitle/webvtt_builder.c:83-88). Local single-file assets always have
// base_time 0, so served segments carry the source file's own header bytes
// verbatim instead; the constant is kept to document the other branch.
const timestampMapHeader = "WEBVTT\r\nX-TIMESTAMP-MAP=MPEGTS:0,LOCAL:00:00:00.000"

// utf8BOM is skipped for identification, exactly like the reference
// (webvtt_format.c:228-231).
var utf8BOM = []byte{0xEF, 0xBB, 0xBF}

// webvttMagic ports WEBVTT_HEADER (vod/subtitle/webvtt_format.c:12).
const webvttMagic = "WEBVTT"

// cueMarker ports WEBVTT_CUE_MARKER (vod/subtitle/webvtt_format.c:13).
const cueMarker = "-->"

// durationEstimateCues ports WEBVTT_DURATION_ESTIMATE_CUES
// (vod/subtitle/webvtt_format.c:13): the duration estimate scans at most the
// last 10 cues, since an earlier cue may end after the last one.
const durationEstimateCues = 10

// Cue is one parsed cue: the identifier line ("" when the timing line stands
// alone), absolute start/end in milliseconds, and Tail, the raw source bytes
// from the end of the end timestamp through the end of the cue block
// (settings blob, payload, and the trailing blank line when one follows).
// Keeping Tail verbatim is what makes rebuilt segments byte-identical: the
// builder copies timings_end..cue_end without touching it
// (webvtt_format.c:756, webvtt_builder.c:132).
type Cue struct {
	ID      string
	StartMs int64
	EndMs   int64
	Tail    string
}

// Doc is a parsed side file: the header bytes preceding the first cue block
// (the track extra_data, webvtt_format.c:516-591), the cue table, and the
// asset duration in milliseconds.
type Doc struct {
	Header     string
	Cues       []Cue
	DurationMs uint64
}

// IsWebVTT sniffs a side file: UTF-8 BOM tolerated, then the WEBVTT magic
// (port of the utf8 branch of webvtt_reader_init,
// vod/subtitle/webvtt_format.c:227-239). Extension alone is not enough; the
// engine calls this only after the mp4 and mkv demuxers decline, so real
// media keep their identification order.
func IsWebVTT(data []byte) bool {
	p := data
	if bytes.HasPrefix(p, utf8BOM) {
		p = p[len(utf8BOM):]
	}
	return bytes.HasPrefix(p, []byte(webvttMagic))
}

// ReadTimestamp parses one timestamp at the start of s and reports the value
// in milliseconds plus the number of bytes consumed.
//
// Port of webvtt_read_timestamp
// (reference/nginx-vod-module/vod/subtitle/webvtt_format_template.h:1-113):
// any number of hour digits, exactly 2 minute digits, an optional ":ss"
// (without it the form is mm:ss, :61-67), "." or "," as the millis separator
// (:70), and 1-3 millis digits with extra digits skipped (:81-105). There are
// no range checks on mm/ss — the reader is deliberately lenient; strictness
// lives in the verifier, not here. A leading "-" clamps to zero (:10-19).
// ok=false (the C's -1) means "not a timestamp".
func ReadTimestamp(s string) (ms int64, consumed int, ok bool) {
	i := 0
	sign := int64(1)
	if i < len(s) && s[i] == '-' {
		i++
		sign = 0 // port of sign=0: negatives clamp to zero, not an error
	}
	hours := int64(0)
	digits := 0
	for i < len(s) && s[i] >= '0' && s[i] <= '9' {
		hours = hours*10 + int64(s[i]-'0')
		i++
		digits++
	}
	if digits == 0 {
		return 0, 0, false
	}
	if i >= len(s) || s[i] != ':' {
		return 0, 0, false
	}
	i++
	if i+1 >= len(s) || !isDigit(s[i]) || !isDigit(s[i+1]) {
		return 0, 0, false
	}
	minutes := int64(s[i]-'0')*10 + int64(s[i+1]-'0')
	i += 2
	var seconds int64
	if i < len(s) && s[i] == ':' {
		i++
		if i+1 >= len(s) || !isDigit(s[i]) || !isDigit(s[i+1]) {
			return 0, 0, false
		}
		seconds = int64(s[i]-'0')*10 + int64(s[i+1]-'0')
		i += 2
	} else {
		// no hours: the first field was minutes
		seconds = minutes
		minutes = hours
		hours = 0
	}
	base := seconds + 60*(minutes+60*hours)
	if i >= len(s) || (s[i] != '.' && s[i] != ',') {
		return sign * 1000 * base, i, true
	}
	i++
	if i >= len(s) || !isDigit(s[i]) {
		return 0, 0, false
	}
	millis := int64(s[i]-'0') * 100
	i++
	if i < len(s) && isDigit(s[i]) {
		millis += int64(s[i]-'0') * 10
		i++
		if i < len(s) && isDigit(s[i]) {
			millis += int64(s[i] - '0')
			i++
			for i < len(s) && isDigit(s[i]) {
				i++
			}
		}
	}
	return sign * (millis + 1000*base), i, true
}

func isDigit(c byte) bool { return c >= '0' && c <= '9' }

// FormatTimestamp renders milliseconds canonically.
//
// Port of webvtt_builder_write_timestamp
// (reference/nginx-vod-module/vod/subtitle/webvtt_builder.c:15-23):
// "%02uD:%02uD:%02uD.%03uD" — every served byte uses this form, which is why
// the verifier can be spec-strict while the reader stays lenient.
func FormatTimestamp(ms int64) string {
	if ms < 0 {
		ms = 0
	}
	return fmt.Sprintf("%02d:%02d:%02d.%03d",
		ms/3600000, (ms/60000)%60, (ms/1000)%60, ms%1000)
}

// rawLine is one source line with its byte offsets, so cue tails can be
// sliced verbatim out of the file.
type rawLine struct {
	start int    // offset of the first byte
	end   int    // offset just past the "\n" (or len(text) at EOF)
	text  string // without the trailing "\n" or "\r\n"
}

func splitLines(text string) []rawLine {
	var out []rawLine
	off := 0
	for off <= len(text) {
		nl := strings.IndexByte(text[off:], '\n')
		var end, next int
		if nl < 0 {
			end, next = len(text), len(text)+1
		} else {
			end, next = off+nl+1, off+nl+1
		}
		line := text[off:end]
		if strings.HasSuffix(line, "\n") {
			line = line[:len(line)-1]
		}
		line = strings.TrimSuffix(line, "\r")
		out = append(out, rawLine{start: off, end: end, text: line})
		if nl < 0 {
			break
		}
		off = next
	}
	return out
}

// Parse reads a whole side file: header, cue ids, lenient timings, settings
// carried opaquely in Tail.
//
// Port of the cue half of webvtt_parse_frames
// (reference/nginx-vod-module/vod/subtitle/webvtt_format.c:510-766): the
// magic line is skipped, the header runs through the newline preceding the
// first cue block (:548-591), a non-blank line directly above a timing line is
// the cue id (:696-714), and a cue runs through the next empty line or EOF
// (:716-721). Cues whose timestamps do not parse, or whose start >= end, are
// skipped (:639-658). Duration is the last-10-cues max end
// (webvtt_estimate_duration, :377-412).
func Parse(src []byte) (*Doc, error) {
	text := string(src)
	lines := splitLines(text)
	if len(lines) == 0 {
		return nil, fmt.Errorf("subtitles: empty file")
	}
	first := lines[0].text
	first = strings.TrimPrefix(first, "\ufeff")
	if !strings.HasPrefix(first, webvttMagic) {
		return nil, fmt.Errorf("subtitles: first line must be WEBVTT")
	}

	// Timing-line indexes (webvtt_find_next_cue, webvtt_format.c:246-271).
	var timing []int
	for i, l := range lines {
		if strings.Contains(l.text, cueMarker) {
			timing = append(timing, i)
		}
	}
	doc := &Doc{}
	if len(timing) == 0 {
		// No cues: the whole file is the header (webvtt_format.c:550-560).
		doc.Header = text
		return doc, nil
	}
	// First cue block: an id line abuts the timing line when the line above
	// is non-blank (webvtt_format.c:563-575).
	block := timing[0]
	if block > 0 && lines[block-1].text != "" {
		block--
	}
	doc.Header = text[:lines[block].start]

	for _, ti := range timing {
		timingText := lines[ti].text
		mark := strings.Index(timingText, cueMarker)
		startMs, _, ok := ReadTimestamp(strings.TrimSpace(timingText[:mark]))
		if !ok {
			continue
		}
		rest := timingText[mark+len(cueMarker):]
		restTrimmed := strings.TrimLeft(rest, " \t")
		wsLen := len(rest) - len(restTrimmed)
		endMs, consumed, ok := ReadTimestamp(restTrimmed)
		if !ok || startMs >= endMs {
			continue
		}
		// Cue id: the line directly above, when non-blank
		// (webvtt_format.c:696-714). The header always ends at a blank
		// line, so for the first cue this only fires when a header line
		// abuts the timing line — which the C then treats as the id too
		// (:563-575).
		id := ""
		if ti > 0 && lines[ti-1].text != "" {
			id = lines[ti-1].text
		}
		// Tail: raw bytes from the end of the end timestamp through the next
		// empty line (inclusive) or EOF (webvtt_format.c:716-721).
		tailStart := lines[ti].start + mark + len(cueMarker) + wsLen + consumed
		blockEnd := len(text)
		for k := ti + 1; k < len(lines); k++ {
			if lines[k].text == "" {
				blockEnd = lines[k].end
				break
			}
		}
		doc.Cues = append(doc.Cues, Cue{
			ID:      id,
			StartMs: startMs,
			EndMs:   endMs,
			Tail:    text[tailStart:blockEnd],
		})
	}

	doc.DurationMs = estimateDuration(doc.Cues)
	return doc, nil
}

// estimateDuration ports webvtt_estimate_duration
// (reference/nginx-vod-module/vod/subtitle/webvtt_format.c:377-412): the max
// end time over at most the last durationEstimateCues cues — an earlier cue
// may end after the last one. For the corpus (ordered, 3 cues) this is the
// last cue end: 11000 ms, matching the reference's PT11.000S MPD and its
// 4.0/4.0/3.0 HLS playlist (total 11 s, not 12 — see the workstream report).
func estimateDuration(cues []Cue) uint64 {
	var duration int64
	n := 0
	for i := len(cues) - 1; i >= 0 && n < durationEstimateCues; i, n = i-1, n+1 {
		if cues[i].EndMs > duration {
			duration = cues[i].EndMs
		}
	}
	if duration < 0 {
		duration = 0
	}
	return uint64(duration)
}

// SegmentBody renders the cues intersecting [windowStartMs, windowEndMs) with
// absolute canonical timestamps.
//
// Port of webvtt_builder_build
// (reference/nginx-vod-module/vod/subtitle/webvtt_builder.c:25-154) for the
// local single-clip case: base_time is 0 (start_time 0 scaled by 90/2^33
// floors to 0, :52), so the source header is copied verbatim (:89-92) and cue
// times are absolute (clip_relative_timestamps is FALSE for both the HLS vtt
// segment and the DASH vtt file handlers). A cue spanning a window boundary
// is therefore repeated in both neighbours — measured on the reference
// (seg-1 and seg-2 both carry the 00:00:03.000 cue). Short bodies are padded
// with newlines to MinSegmentSize (:136-141).
func SegmentBody(doc *Doc, windowStartMs, windowEndMs uint64) []byte {
	var b strings.Builder
	b.WriteString(doc.Header)
	for _, c := range doc.Cues {
		if !(c.StartMs < int64(windowEndMs) && c.EndMs > int64(windowStartMs)) {
			continue
		}
		if c.ID != "" {
			b.WriteString(c.ID)
			b.WriteString("\n")
		}
		b.WriteString(FormatTimestamp(c.StartMs))
		b.WriteString(" --> ")
		b.WriteString(FormatTimestamp(c.EndMs))
		b.WriteString(c.Tail)
	}
	out := b.String()
	for len(out) < MinSegmentSize {
		out += "\n"
	}
	return []byte(out)
}

// SegmentBodyOptions is SegmentBody with the per-request SegmentOptions
// applied. Only a non-zero MPEGTSOffset changes the bytes.
func SegmentBodyOptions(doc *Doc, windowStartMs, windowEndMs uint64, opts SegmentOptions) []byte {
	return WithMPEGTSOffset(SegmentBody(doc, windowStartMs, windowEndMs), opts.MPEGTSOffset)
}

// WithMPEGTSOffset rewrites the X-TIMESTAMP-MAP header of an already built
// segment body to ticks (90 kHz) and returns the result. A zero offset returns
// body unchanged, which is what the remux path always passes.
//
// It exists as a separate step because the engine owns the parsed document
// while the HTTP layer owns the route: the server knows that a -q route is a
// transcode, so it applies the offset to the body the engine built (plan D4).
// The timestamp line is replaced in place when the source has one (side-file
// WebVTT) and inserted after the signature line when it does not (a converted
// embedded subtitle, whose header is just "WEBVTT"), so the rest of the header
// and every cue stay byte-identical.
func WithMPEGTSOffset(body []byte, ticks uint64) []byte {
	if ticks == 0 {
		return body
	}
	line := fmt.Sprintf("X-TIMESTAMP-MAP=MPEGTS:%d,LOCAL:00:00:00.000", ticks)
	s := string(body)
	nl := strings.IndexByte(s, '\n')
	if nl < 0 {
		return []byte(line + "\n" + s)
	}
	head, rest := s[:nl+1], s[nl+1:]
	if i := strings.Index(rest, "X-TIMESTAMP-MAP="); i >= 0 {
		start := strings.LastIndexByte(rest[:i], '\n') + 1
		end := strings.IndexByte(rest[i:], '\n')
		if end < 0 {
			end = len(rest)
		} else {
			end += i + 1 // the whole old line, its newline included
		}
		return []byte(head + rest[:start] + line + "\n" + rest[end:])
	}
	return []byte(head + line + "\n" + rest)
}

// NewTrack ports the track half of subtitle_parse
// (reference/nginx-vod-module/vod/subtitle/subtitle_format.c:58-146): one
// subtitle track at Timescale, duration from the estimate, and — with no
// sequence language to inherit — the English default (:89-97: lang_str "eng",
// language VOD_LANG_EN, label from lang_get_native_name = "English").
// Bitrate is the file size over the duration (:138). Frames stay empty: cue
// bodies are rendered from the Doc, not from a frame table.
func NewTrack(doc *Doc, sourceLen int) media.Track {
	full := doc.DurationMs
	duration := doc.DurationMs
	if full == 0 {
		full = 1 // full duration must not be empty (subtitle_format.c:122-125)
	}
	var bitrate uint32
	if full != 0 {
		bitrate = uint32(uint64(sourceLen) * 1000 * 8 / full)
	}
	return media.Track{
		MediaInfo: media.MediaInfo{
			MediaType:       media.MediaTypeSubtitle,
			Timescale:       Timescale,
			FramesTimescale: Timescale,
			FullDuration:    full,
			Duration:        duration,
			DurationMillis:  uint32(duration),
			Bitrate:         bitrate,
			CodecID:         media.CodecWebVTT,
			Tags:            media.Tags{LangStr: "eng", Label: "English"},
		},
		Index:               0,
		TotalFramesDuration: duration,
	}
}
