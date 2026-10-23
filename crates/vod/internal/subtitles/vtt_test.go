package subtitles

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/media"
)

func corpus(t *testing.T) []byte {
	t.Helper()
	data, err := os.ReadFile(filepath.Join("..", "..", "tests", "corpus", "files", "subs_en.vtt"))
	if err != nil {
		t.Skipf("corpus not present: %v", err)
	}
	return data
}

func TestReadTimestamp(t *testing.T) {
	cases := []struct {
		in       string
		ms       int64
		consumed int
		ok       bool
	}{
		// canonical forms
		{"00:00:00.000", 0, 12, true},
		{"00:00:02.500", 2500, 12, true},
		{"00:00:05.750", 5750, 12, true},
		{"00:00:11.000", 11000, 12, true},
		{"01:02:03.004", 3723004, 12, true},
		// mm:ss.mmm short form (template :61-67)
		{"03:25.500", 205500, 9, true},
		// lenient millis: 1-2 digits, comma separator, extra digits skipped
		{"00:00:01.5", 1500, 10, true},
		{"00:00:01,25", 1250, 11, true},
		{"00:00:01.2345", 1234, 13, true},
		// no millis at all (template :70-78)
		{"00:00:01", 1000, 8, true},
		// the short form needs no seconds colon either: "00:00" is mm:ss = 0
		{"00:00", 0, 5, true},
		// hour field is any digit run, not exactly 2
		{"0:00.000", 0, 8, true},
		// negative clamps to zero (template :10-19, sign=0)
		{"-00:00:01.000", 0, 13, true},
		// failures
		{"", 0, 0, false},
		{"abc", 0, 0, false},
		{"00", 0, 0, false},   // no colon at all
		{"00:0", 0, 0, false}, // minute field needs exactly 2 digits
	}
	for _, c := range cases {
		ms, n, ok := ReadTimestamp(c.in)
		if ok != c.ok || ms != c.ms || (ok && n != c.consumed) {
			t.Errorf("ReadTimestamp(%q) = (%d, %d, %v), want (%d, %d, %v)",
				c.in, ms, n, ok, c.ms, c.consumed, c.ok)
		}
	}
}

func TestFormatTimestamp(t *testing.T) {
	cases := []struct {
		ms   int64
		want string
	}{
		{0, "00:00:00.000"},
		{2500, "00:00:02.500"},
		{5750, "00:00:05.750"},
		{11000, "00:00:11.000"},
		{3723004, "01:02:03.004"},
	}
	for _, c := range cases {
		if got := FormatTimestamp(c.ms); got != c.want {
			t.Errorf("FormatTimestamp(%d) = %q, want %q", c.ms, got, c.want)
		}
	}
}

func TestParseCorpus(t *testing.T) {
	data := corpus(t)
	if !IsWebVTT(data) {
		t.Fatal("corpus side file not sniffed as WebVTT")
	}
	doc, err := Parse(data)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	if len(doc.Cues) != 3 {
		t.Fatalf("got %d cues, want 3", len(doc.Cues))
	}
	want := [][2]int64{{0, 2500}, {3000, 5750}, {9000, 11000}}
	for i, w := range want {
		if doc.Cues[i].StartMs != w[0] || doc.Cues[i].EndMs != w[1] {
			t.Errorf("cue %d = %d-->%d, want %d-->%d",
				i, doc.Cues[i].StartMs, doc.Cues[i].EndMs, w[0], w[1])
		}
		if doc.Cues[i].ID != "" {
			t.Errorf("cue %d id = %q, want empty", i, doc.Cues[i].ID)
		}
	}
	if doc.DurationMs != 11000 {
		t.Errorf("DurationMs = %d, want 11000", doc.DurationMs)
	}
	if doc.Header != "WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:0,LOCAL:00:00:00.000\n\n" {
		t.Errorf("header = %q", doc.Header)
	}
}

func TestSegmentBodiesByteExact(t *testing.T) {
	data := corpus(t)
	doc, err := Parse(data)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	// Measured reference bodies (fetched from :8001, 2026-10-20).
	seg1 := "WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:0,LOCAL:00:00:00.000\n\n" +
		"00:00:00.000 --> 00:00:02.500\nfirst subtitle line\n\n" +
		"00:00:03.000 --> 00:00:05.750\nsecond subtitle line\nspanning a segment boundary\n\n"
	seg2 := "WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:0,LOCAL:00:00:00.000\n\n" +
		"00:00:03.000 --> 00:00:05.750\nsecond subtitle line\nspanning a segment boundary\n\n"
	seg3 := "WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:0,LOCAL:00:00:00.000\n\n" +
		"00:00:09.000 --> 00:00:11.000\nthird subtitle line\n"
	for i, c := range []struct {
		start, end uint64
		want       string
	}{
		{0, 4000, seg1},
		{4000, 8000, seg2},
		{8000, 11000, seg3},
	} {
		if got := string(SegmentBody(doc, c.start, c.end)); got != c.want {
			t.Errorf("segment %d body mismatch:\n got %q\nwant %q", i+1, got, c.want)
		}
	}
}

// TestSegmentBodyMPEGTSOffset pins plans D4: WithMPEGTSOffset(0) keeps the
// remux bytes (the golden above), and BaseOffsetTicks moves only the
// X-TIMESTAMP-MAP value, leaving every cue byte-identical.
func TestSegmentBodyMPEGTSOffset(t *testing.T) {
	data := corpus(t)
	doc, err := Parse(data)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	plain := SegmentBody(doc, 0, 4000)
	offset := WithMPEGTSOffset(plain, BaseOffsetTicks)

	if got := string(WithMPEGTSOffset(plain, 0)); got != string(plain) {
		t.Errorf("zero offset changed the remux body:\n got %q\nwant %q", got, plain)
	}
	if !strings.Contains(string(plain), "X-TIMESTAMP-MAP=MPEGTS:0,LOCAL:00:00:00.000") {
		t.Errorf("remux body lacks the reference map: %q", plain)
	}
	const line = "X-TIMESTAMP-MAP=MPEGTS:900000,LOCAL:00:00:00.000"
	if n := strings.Count(string(offset), line); n != 1 {
		t.Errorf("offset body has %d copies of %q, want exactly 1: %q", n, line, offset)
	}
	if strings.Contains(string(offset), "MPEGTS:0,") {
		t.Errorf("offset body still carries MPEGTS:0: %q", offset)
	}
	// Everything from the blank line that ends the header on is the cue body,
	// and it must not move.
	pi, oi := bytes.Index(plain, []byte("\n\n")), bytes.Index(offset, []byte("\n\n"))
	if pi < 0 || oi < 0 {
		t.Fatalf("no header terminator: plain=%q offset=%q", plain, offset)
	}
	if !bytes.Equal(plain[pi:], offset[oi:]) {
		t.Errorf("cues changed with the offset:\n plain %q\noffset %q", plain[pi:], offset[oi:])
	}

	// A converted embedded subtitle has only the signature header; the map is
	// inserted after it rather than replacing anything.
	embedded := []byte("WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nline\n")
	want := "WEBVTT\n" + line + "\n\n00:00:01.000 --> 00:00:02.000\nline\n"
	if got := string(WithMPEGTSOffset(embedded, BaseOffsetTicks)); got != want {
		t.Errorf("inserted map:\n got %q\nwant %q", got, want)
	}
	if got := WithMPEGTSOffset(embedded, 0); !bytes.Equal(got, embedded) {
		t.Errorf("zero offset rewrote the body: %q", got)
	}

	// A cue that merely mentions the marker is not a header line: only the
	// header block may be rewritten.
	cue := []byte("WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nX-TIMESTAMP-MAP=old\n")
	wantCue := "WEBVTT\n" + line + "\n\n00:00:01.000 --> 00:00:02.000\nX-TIMESTAMP-MAP=old\n"
	if got := string(WithMPEGTSOffset(cue, BaseOffsetTicks)); got != wantCue {
		t.Errorf("cue text was rewritten:\n got %q\nwant %q", got, wantCue)
	}
}

func TestNewTrack(t *testing.T) {
	data := corpus(t)
	doc, err := Parse(data)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	tr := NewTrack(doc, len(data))
	if tr.MediaInfo.MediaType != media.MediaTypeSubtitle {
		t.Errorf("media type = %d, want subtitle", uint32(tr.MediaInfo.MediaType))
	}
	if tr.MediaInfo.Timescale != 1000 {
		t.Errorf("timescale = %d, want 1000", tr.MediaInfo.Timescale)
	}
	if tr.MediaInfo.DurationMillis != 11000 {
		t.Errorf("DurationMillis = %d, want 11000", tr.MediaInfo.DurationMillis)
	}
	if tr.MediaInfo.Tags.LangStr != "eng" || tr.MediaInfo.Tags.Label != "English" {
		t.Errorf("tags = %+v, want eng/English", tr.MediaInfo.Tags)
	}
	if want := uint32(uint64(len(data)) * 1000 * 8 / 11000); tr.MediaInfo.Bitrate != want {
		t.Errorf("bitrate = %d, want %d", tr.MediaInfo.Bitrate, want)
	}
}
