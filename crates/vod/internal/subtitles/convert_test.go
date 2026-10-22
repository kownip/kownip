package subtitles

// Tests for the container-block converters (task B1a). The rules are the
// design's: tag handling and escaping for SRT, override/control-sequence
// handling and ReadOrder ordering for ASS/SSA, pass-through for WebVTT, and
// the BlockDuration -> next start -> +2 s duration fallback for all three.

import (
	"strings"
	"testing"
)

func payloadOf(doc *Doc, i int) string {
	if i >= len(doc.Cues) {
		return "<missing>"
	}
	return doc.Cues[i].Tail
}

func TestFromSRTBlocks(t *testing.T) {
	t.Run("escaping and allowed tags", func(t *testing.T) {
		doc := FromSRTBlocks([]Block{{
			StartMs: 500, DurationMs: 1500,
			Data: []byte(`Hello <i>world</i> & <b>x</b> <font color="red">red</font> <u>u</u> tail<`),
		}})
		if len(doc.Cues) != 1 {
			t.Fatalf("cues = %d, want 1", len(doc.Cues))
		}
		want := "\nHello <i>world</i> &amp; <b>x</b> red <u>u</u> tail&lt;\n\n"
		if got := doc.Cues[0].Tail; got != want {
			t.Errorf("tail = %q, want %q", got, want)
		}
		if doc.Cues[0].StartMs != 500 || doc.Cues[0].EndMs != 2000 {
			t.Errorf("timing = %d..%d, want 500..2000", doc.Cues[0].StartMs, doc.Cues[0].EndMs)
		}
		if doc.Header != "WEBVTT\n\n" {
			t.Errorf("header = %q", doc.Header)
		}
		if doc.DurationMs != 2000 {
			t.Errorf("duration = %d, want 2000", doc.DurationMs)
		}
	})

	t.Run("an8 CRLF and BOM", func(t *testing.T) {
		doc := FromSRTBlocks([]Block{{
			StartMs: 0, DurationMs: 1000,
			Data: []byte("\ufeff{\\an8}Line1\r\nLine2\r\n"),
		}})
		if len(doc.Cues) != 1 {
			t.Fatalf("cues = %d, want 1", len(doc.Cues))
		}
		want := " line:10%\nLine1\nLine2\n\n"
		if got := doc.Cues[0].Tail; got != want {
			t.Errorf("tail = %q, want %q", got, want)
		}
	})

	t.Run("empty cue skipped", func(t *testing.T) {
		doc := FromSRTBlocks([]Block{{StartMs: 0, DurationMs: 1000, Data: []byte(" \r\n\t ")}})
		if len(doc.Cues) != 0 {
			t.Fatalf("cues = %d, want 0", len(doc.Cues))
		}
	})

	t.Run("duration falls back to the next block then 2s", func(t *testing.T) {
		doc := FromSRTBlocks([]Block{
			{StartMs: 0, Data: []byte("a")},
			{StartMs: 1500, Data: []byte("b")},
		})
		if len(doc.Cues) != 2 {
			t.Fatalf("cues = %d, want 2", len(doc.Cues))
		}
		if doc.Cues[0].EndMs != 1500 {
			t.Errorf("first end = %d, want 1500 (next start)", doc.Cues[0].EndMs)
		}
		if doc.Cues[1].EndMs != 3500 {
			t.Errorf("last end = %d, want 3500 (start + 2s)", doc.Cues[1].EndMs)
		}
	})
}

func TestFromASSBlocks(t *testing.T) {
	t.Run("overrides and control sequences", func(t *testing.T) {
		doc := FromASSBlocks([]Block{{
			StartMs: 500, DurationMs: 1500,
			Data: []byte(`0,0,Default,,0,0,0,,{\i1}Italic{\i0} and {\b1}bold{\b0}\Nnew line\hand & <tag>`),
		}})
		if len(doc.Cues) != 1 {
			t.Fatalf("cues = %d, want 1", len(doc.Cues))
		}
		want := "\n<i>Italic</i> and <b>bold</b>\nnew line\u00a0and &amp; &lt;tag&gt;\n\n"
		if got := doc.Cues[0].Tail; got != want {
			t.Errorf("tail = %q, want %q", got, want)
		}
	})

	t.Run("an8 becomes a line setting", func(t *testing.T) {
		doc := FromASSBlocks([]Block{{
			StartMs: 600, DurationMs: 1400,
			Data: []byte(`1,0,Default,,0,0,0,,{\an8}Top\htext`),
		}})
		if got, want := payloadOf(doc, 0), " line:10%\nTop\u00a0text\n\n"; got != want {
			t.Errorf("tail = %q, want %q", got, want)
		}
	})

	t.Run("read order sorts and dedupes", func(t *testing.T) {
		doc := FromASSBlocks([]Block{
			{StartMs: 2000, DurationMs: 1000, Data: []byte(`2,0,Default,,0,0,0,,second`)},
			{StartMs: 0, DurationMs: 1000, Data: []byte(`3,0,Default,,0,0,0,,third`)},
			{StartMs: 0, DurationMs: 1000, Data: []byte(`3,0,Default,,0,0,0,,third duplicate`)},
		})
		if len(doc.Cues) != 2 {
			t.Fatalf("cues = %d, want 2 (duplicate ReadOrder dropped)", len(doc.Cues))
		}
		if doc.Cues[0].StartMs != 0 || !strings.Contains(doc.Cues[0].Tail, "third") ||
			strings.Contains(doc.Cues[0].Tail, "duplicate") {
			t.Errorf("first cue = %+v", doc.Cues[0])
		}
		if doc.Cues[1].StartMs != 2000 || !strings.Contains(doc.Cues[1].Tail, "second") {
			t.Errorf("second cue = %+v", doc.Cues[1])
		}
	})

	t.Run("comments malformed and SSA shape", func(t *testing.T) {
		doc := FromASSBlocks([]Block{
			{StartMs: 0, DurationMs: 1000, Data: []byte("Comment: 0,0,Default,,0,0,0,,hidden")},
			{StartMs: 0, DurationMs: 1000, Data: []byte("bad,line")},
			{StartMs: 0, DurationMs: 1000, Data: []byte("4,Marked=0,Default,,0,0,0,,SSA text")},
			{StartMs: 500, DurationMs: 1000, Data: []byte("not an event at all")},
		})
		if len(doc.Cues) != 1 {
			t.Fatalf("cues = %d, want 1: %+v", len(doc.Cues), doc.Cues)
		}
		if !strings.Contains(doc.Cues[0].Tail, "SSA text") {
			t.Errorf("tail = %q, want the SSA event text", doc.Cues[0].Tail)
		}
	})

	t.Run("duration falls back to the next start", func(t *testing.T) {
		doc := FromASSBlocks([]Block{
			{StartMs: 0, Data: []byte(`1,0,Default,,0,0,0,,a`)},
			{StartMs: 1200, Data: []byte(`2,0,Default,,0,0,0,,b`)},
		})
		if len(doc.Cues) != 2 {
			t.Fatalf("cues = %d, want 2", len(doc.Cues))
		}
		if doc.Cues[0].EndMs != 1200 || doc.Cues[1].EndMs != 3200 {
			t.Errorf("ends = %d,%d, want 1200,3200", doc.Cues[0].EndMs, doc.Cues[1].EndMs)
		}
	})
}

func TestFromWebVTTBlocks(t *testing.T) {
	t.Run("payload passes through", func(t *testing.T) {
		doc := FromWebVTTBlocks([]Block{{StartMs: 600, DurationMs: 1500, Data: []byte("WebVTT cue one")}})
		if got, want := payloadOf(doc, 0), "\nWebVTT cue one\n\n"; got != want {
			t.Errorf("tail = %q, want %q", got, want)
		}
		if doc.DurationMs != 2100 {
			t.Errorf("duration = %d, want 2100", doc.DurationMs)
		}
	})

	t.Run("BOM CRLF and an echoed header", func(t *testing.T) {
		doc := FromWebVTTBlocks([]Block{{
			StartMs: 0, DurationMs: 1000,
			Data: []byte("\ufeffWEBVTT\r\n\r\nline1\r\nline2\r\n"),
		}})
		if got, want := payloadOf(doc, 0), "\nline1\nline2\n\n"; got != want {
			t.Errorf("tail = %q, want %q", got, want)
		}
	})

	t.Run("empty block skipped", func(t *testing.T) {
		doc := FromWebVTTBlocks([]Block{{StartMs: 0, DurationMs: 1000, Data: []byte(" \r\n")}})
		if len(doc.Cues) != 0 {
			t.Fatalf("cues = %d, want 0", len(doc.Cues))
		}
	})
}

// movTextSample builds one 3GPP timed-text sample: a 2-byte big-endian text
// length followed by the payload and, optionally, trailing modifier atoms
// (styl/hlit/tbox), which the converter must ignore.
func movTextSample(text string, atoms ...string) []byte {
	out := []byte{byte(len(text) >> 8), byte(len(text))}
	out = append(out, text...)
	for _, a := range atoms {
		out = append(out, a...)
	}
	return out
}

func TestFromMovTextBlocks(t *testing.T) {
	t.Run("length prefix and trailing atoms", func(t *testing.T) {
		// "Hello & welcome" + a styl atom (italic range, 12 bytes).
		styl := "\x00\x00\x00\x16styl\x00\x01\x00\x00\x00\x05"
		doc := FromMovTextBlocks([]Block{{
			StartMs: 500, DurationMs: 1500,
			Data: movTextSample("Hello & welcome", styl),
		}})
		if len(doc.Cues) != 1 {
			t.Fatalf("cues = %d, want 1", len(doc.Cues))
		}
		if got, want := doc.Cues[0].Tail, "\nHello &amp; welcome\n\n"; got != want {
			t.Errorf("tail = %q, want %q (styl atom must be ignored, text escaped)", got, want)
		}
		if doc.Cues[0].StartMs != 500 || doc.Cues[0].EndMs != 2000 {
			t.Errorf("timing = %d..%d, want 500..2000", doc.Cues[0].StartMs, doc.Cues[0].EndMs)
		}
		if doc.Header != DocHeader || doc.DurationMs != 2000 {
			t.Errorf("header %q duration %d", doc.Header, doc.DurationMs)
		}
	})

	t.Run("empty samples are cue gaps", func(t *testing.T) {
		doc := FromMovTextBlocks([]Block{
			{StartMs: 0, DurationMs: 500, Data: []byte{0, 0}},
			{StartMs: 500, DurationMs: 1500, Data: movTextSample("shown")},
			{StartMs: 2000, DurationMs: 1000, Data: []byte{0, 0}},
		})
		if len(doc.Cues) != 1 {
			t.Fatalf("cues = %d, want 1: %+v", len(doc.Cues), doc.Cues)
		}
		if doc.Cues[0].StartMs != 500 || !strings.Contains(doc.Cues[0].Tail, "shown") {
			t.Errorf("cue = %+v", doc.Cues[0])
		}
	})

	t.Run("newlines and escaping", func(t *testing.T) {
		doc := FromMovTextBlocks([]Block{{
			StartMs: 0, DurationMs: 1000,
			Data: movTextSample("a\r\n<b> & c"),
		}})
		if len(doc.Cues) != 1 {
			t.Fatalf("cues = %d, want 1", len(doc.Cues))
		}
		if got, want := doc.Cues[0].Tail, "\na\n&lt;b&gt; &amp; c\n\n"; got != want {
			t.Errorf("tail = %q, want %q", got, want)
		}
	})

	t.Run("truncated and malformed samples never panic", func(t *testing.T) {
		doc := FromMovTextBlocks([]Block{
			{StartMs: 0, DurationMs: 1000, Data: nil},
			{StartMs: 1000, DurationMs: 1000, Data: []byte{0}},
			// Declares 200 bytes of text but carries 3: skip, never panic and
			// never turn the trailing atoms into visible text.
			{StartMs: 2000, DurationMs: 1000, Data: []byte{0, 200, 'a', 'b', 'c'}},
			{StartMs: 3000, DurationMs: 1000, Data: movTextSample("")},
		})
		if len(doc.Cues) != 0 {
			t.Fatalf("cues = %d, want 0: %+v", len(doc.Cues), doc.Cues)
		}
		if doc.DurationMs != 0 {
			t.Errorf("duration = %d, want 0", doc.DurationMs)
		}
	})

	t.Run("duration falls back to the next start then 2s", func(t *testing.T) {
		doc := FromMovTextBlocks([]Block{
			{StartMs: 0, Data: movTextSample("a")},
			{StartMs: 1200, Data: movTextSample("b")},
		})
		if len(doc.Cues) != 2 {
			t.Fatalf("cues = %d, want 2", len(doc.Cues))
		}
		if doc.Cues[0].EndMs != 1200 || doc.Cues[1].EndMs != 3200 {
			t.Errorf("ends = %d,%d, want 1200,3200", doc.Cues[0].EndMs, doc.Cues[1].EndMs)
		}
	})
}

// TestConvertedDocsServe checks that a converted Doc flows through the
// existing builder unchanged (phase B1b relies on this).
func TestConvertedDocsServe(t *testing.T) {
	doc := FromSRTBlocks([]Block{
		{StartMs: 500, DurationMs: 1500, Data: []byte("one & two")},
		{StartMs: 2500, DurationMs: 1500, Data: []byte("three")},
	})
	got := string(SegmentBody(doc, 0, 4000))
	want := "WEBVTT\n\n" +
		"00:00:00.500 --> 00:00:02.000\none &amp; two\n\n" +
		"00:00:02.500 --> 00:00:04.000\nthree\n\n"
	if got != want {
		t.Errorf("segment body:\n%q\nwant:\n%q", got, want)
	}
	// A window whose start is inside the first cue repeats it, exactly like
	// the side-file builder.
	if body := string(SegmentBody(doc, 1000, 4000)); !strings.Contains(body, "00:00:02.500") ||
		!strings.Contains(body, "00:00:00.500") {
		t.Errorf("window 1000..4000 lost an overlapping cue: %q", body)
	}
}

func FuzzConverters(f *testing.F) {
	f.Add([]byte("1\n00:00:01,000 --> 00:00:02,000\nHello & <i>world</i>\n"), uint8(0))
	f.Add([]byte(`0,0,Default,,0,0,0,,{\i1}x{\i0}\Nnext`), uint8(1))
	f.Add([]byte("0,Marked=0,Default,,0,0,0,,{\\an8}top"), uint8(2))
	f.Add([]byte("WEBVTT\n\n00:00:00.000 --> 00:00:01.000\ncue"), uint8(3))
	f.Fuzz(func(t *testing.T, data []byte, kind uint8) {
		blocks := []Block{
			{StartMs: 0, DurationMs: 1000, Data: data},
			{StartMs: 2000, Data: data},
		}
		var doc *Doc
		switch kind % 3 {
		case 0:
			doc = FromSRTBlocks(blocks)
		case 1:
			doc = FromASSBlocks(blocks)
		default:
			doc = FromWebVTTBlocks(blocks)
		}
		if doc == nil {
			t.Fatal("converter returned nil")
		}
		// Serving must not panic on whatever came out either.
		_ = SegmentBody(doc, 0, 4000)
	})
}
