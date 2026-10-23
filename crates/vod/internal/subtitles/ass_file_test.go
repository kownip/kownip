package subtitles

// Tests for BuildASSFile (task B4a, part 1). The rules are the ones in
// ass_file.go: CodecPrivate kept verbatim as the header, Matroska event blocks
// rebuilt as Dialogue lines with H:MM:SS.cc times, ReadOrder sorting, and
// malformed blocks skipped.

import (
	"fmt"
	"math"
	"strings"
	"testing"
)

const testCodecPrivate = "[Script Info]\nScriptType: v4.00+\n\n[V4+ Styles]\nFormat: Name, Fontname\nStyle: Default,Arial\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"

func TestBuildASSFile(t *testing.T) {
	t.Run("header preserved verbatim", func(t *testing.T) {
		out := string(BuildASSFile([]byte(testCodecPrivate), []Block{
			{StartMs: 1000, DurationMs: 2000, Data: []byte("0,0,Default,,0,0,0,,Hi")},
		}))
		want := testCodecPrivate + "Dialogue: 0,0:00:01.00,0:00:03.00,Default,,0,0,0,,Hi\n"
		if out != want {
			t.Errorf("output =\n%q\nwant\n%q", out, want)
		}
	})

	t.Run("trailing line breaks normalised to one", func(t *testing.T) {
		cp := strings.TrimSuffix(testCodecPrivate, "\n") + "\r\n\r\n\n"
		out := string(BuildASSFile([]byte(cp), nil))
		if want := strings.TrimSuffix(testCodecPrivate, "\n") + "\n"; out != want {
			t.Errorf("output = %q, want %q", out, want)
		}
	})

	t.Run("empty CodecPrivate gets the default header", func(t *testing.T) {
		for _, cp := range [][]byte{nil, []byte{}, []byte(" \r\n\t")} {
			out := string(BuildASSFile(cp, []Block{
				{StartMs: 0, DurationMs: 500, Data: []byte("0,0,Default,,0,0,0,,x")},
			}))
			want := defaultASSHeader + "Dialogue: 0,0:00:00.00,0:00:00.50,Default,,0,0,0,,x\n"
			if out != want {
				t.Errorf("cp=%q: output =\n%q\nwant\n%q", cp, out, want)
			}
			if !strings.Contains(out, "[V4+ Styles]\n") || !strings.Contains(out, "Style: Default,") {
				t.Errorf("cp=%q: default header lacks a Default style", cp)
			}
		}
	})

	t.Run("time formatting", func(t *testing.T) {
		cases := []struct {
			name               string
			startMs, durMs     int64
			wantStart, wantEnd string
		}{
			{"zero", 0, 0, "0:00:00.00", "0:00:05.00"},
			{"centiseconds", 1234, 1000, "0:00:01.23", "0:00:02.23"},
			{"rounds down sub-centisecond", 9, 19, "0:00:00.00", "0:00:00.02"},
			{"just under an hour", 3599999, 1, "0:59:59.99", "1:00:00.00"},
			{"exactly one hour", 3600000, 60000, "1:00:00.00", "1:01:00.00"},
			{"ten hours", 36000000, 0, "10:00:00.00", "10:00:05.00"},
			{"hundred hours", 360000000, 10, "100:00:00.00", "100:00:00.01"},
			{"negative start clamps", -500, 1000, "0:00:00.00", "0:00:00.50"},
			{"overflowing end clamps", math.MaxInt64 - 5, math.MaxInt64, "2562047788015:12:55.80", "2562047788015:12:55.80"},
		}
		for _, c := range cases {
			t.Run(c.name, func(t *testing.T) {
				out := string(BuildASSFile(nil, []Block{
					{StartMs: c.startMs, DurationMs: c.durMs, Data: []byte("0,0,Default,,0,0,0,,x")},
				}))
				want := "Dialogue: 0," + c.wantStart + "," + c.wantEnd + ",Default,,0,0,0,,x\n"
				if !strings.HasSuffix(out, want) {
					t.Errorf("output ends %q, want suffix %q", out, want)
				}
			})
		}
	})

	t.Run("comma in text kept", func(t *testing.T) {
		out := string(BuildASSFile(nil, []Block{
			{StartMs: 0, DurationMs: 1000, Data: []byte("0,0,Default,Bob,0,0,0,,Well, yes, no,{\\i1}ok")},
		}))
		want := "Dialogue: 0,0:00:00.00,0:00:01.00,Default,Bob,0,0,0,,Well, yes, no,{\\i1}ok\n"
		if !strings.HasSuffix(out, want) {
			t.Errorf("output ends %q, want suffix %q", out, want)
		}
	})

	t.Run("events sorted by ReadOrder, ties keep block order", func(t *testing.T) {
		out := string(BuildASSFile(nil, []Block{
			{StartMs: 3000, DurationMs: 100, Data: []byte("3,0,Default,,0,0,0,,third")},
			{StartMs: 2000, DurationMs: 100, Data: []byte("1,0,Default,,0,0,0,,first")},
			{StartMs: 1000, DurationMs: 100, Data: []byte("2,0,Default,,0,0,0,,second-a")},
			{StartMs: 500, DurationMs: 100, Data: []byte("2,0,Default,,0,0,0,,second-b")},
		}))
		body := out[len(defaultASSHeader):]
		var texts []string
		for _, line := range strings.Split(strings.TrimSuffix(body, "\n"), "\n") {
			texts = append(texts, line[strings.LastIndex(line, ",")+1:])
		}
		want := []string{"first", "second-a", "second-b", "third"}
		if strings.Join(texts, " ") != strings.Join(want, " ") {
			t.Errorf("order = %v, want %v", texts, want)
		}
	})

	t.Run("malformed and comment lines skipped", func(t *testing.T) {
		out := string(BuildASSFile(nil, []Block{
			{StartMs: 0, DurationMs: 100, Data: []byte("1,2,3")},
			{StartMs: 0, DurationMs: 100, Data: []byte("")},
			{StartMs: 0, DurationMs: 100, Data: []byte("Comment: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,note")},
			{StartMs: 0, DurationMs: 100, Data: []byte("4,0,Default,,0,0,0,,kept")},
		}))
		if strings.Count(out, "Dialogue:") != 1 || !strings.HasSuffix(out, ",kept\n") {
			t.Errorf("output = %q, want only the one valid event", out)
		}
	})

	t.Run("empty text kept", func(t *testing.T) {
		out := string(BuildASSFile(nil, []Block{
			{StartMs: 0, DurationMs: 100, Data: []byte("0,0,Default,,0,0,0,,")},
		}))
		if !strings.HasSuffix(out, ",Default,,0,0,0,,\n") {
			t.Errorf("output = %q, want an event with empty text", out)
		}
	})

	t.Run("multi-line block and CRLF", func(t *testing.T) {
		out := string(BuildASSFile(nil, []Block{
			{StartMs: 0, DurationMs: 100, Data: []byte("1,0,Default,,0,0,0,,a\r\n2,0,Default,,0,0,0,,b\n")},
		}))
		if strings.Count(out, "Dialogue:") != 2 || !strings.HasSuffix(out, ",,a\nDialogue: 0,0:00:00.00,0:00:00.10,Default,,0,0,0,,b\n") {
			t.Errorf("output = %q, want two events, one per line", out)
		}
	})

	t.Run("prefixed Dialogue input accepted", func(t *testing.T) {
		out := string(BuildASSFile(nil, []Block{
			{StartMs: 0, DurationMs: 100, Data: []byte("Dialogue: 5,0,Default,,0,0,0,,p")},
		}))
		if !strings.HasSuffix(out, "Dialogue: 0,0:00:00.00,0:00:00.10,Default,,0,0,0,,p\n") {
			t.Errorf("output = %q", out)
		}
	})

	t.Run("text bytes preserved", func(t *testing.T) {
		text := `{\pos(10,20)}Line one\NLine two\hend {\an8}ü`
		out := string(BuildASSFile(nil, []Block{
			{StartMs: 0, DurationMs: 100, Data: []byte("0,0,Default,,0,0,0,," + text)},
		}))
		if !strings.HasSuffix(out, ",,"+text+"\n") {
			t.Errorf("output = %q, want text %q intact", out, text)
		}
	})
}

// TestBuildASSFileZeroDuration covers blocks with no duration: an explicit zero,
// a field left out (the Go zero value, so the same input), and a negative value.
// Each must produce one Dialogue line with end > start and must not panic. As
// the only block it has no later start, so it lasts assTailMs.
func TestBuildASSFileZeroDuration(t *testing.T) {
	cases := []struct {
		name  string
		block Block
	}{
		{"explicit zero duration", Block{StartMs: 1500, DurationMs: 0, Data: []byte("0,0,Default,,0,0,0,,x")}},
		{"duration missing", Block{StartMs: 1500, Data: []byte("0,0,Default,,0,0,0,,x")}},
		{"negative duration", Block{StartMs: 1500, DurationMs: -40, Data: []byte("0,0,Default,,0,0,0,,x")}},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			out := string(BuildASSFile([]byte(testCodecPrivate), []Block{c.block}))
			var dialogue []string
			for _, line := range strings.Split(out, "\n") {
				if strings.HasPrefix(line, "Dialogue:") {
					dialogue = append(dialogue, line)
				}
			}
			if len(dialogue) != 1 {
				t.Fatalf("got %d Dialogue lines, want 1:\n%s", len(dialogue), out)
			}
			f := strings.SplitN(dialogue[0], ",", 4)
			if len(f) != 4 {
				t.Fatalf("Dialogue line has %d leading fields: %q", len(f), dialogue[0])
			}
			start, end := assTestCentiseconds(t, f[1]), assTestCentiseconds(t, f[2])
			if want := "0:00:01.50"; f[1] != want {
				t.Errorf("start = %q, want %s", f[1], want)
			}
			if want := "0:00:06.50"; f[2] != want {
				t.Errorf("end = %q, want %s (start + assTailMs)", f[2], want)
			}
			if end <= start {
				t.Errorf("end %s not after start %s: %q", f[2], f[1], dialogue[0])
			}
		})
	}
}

// assDialogueSpans maps each Dialogue line's text (the last field, which these
// tests keep free of commas) to "start-end".
func assDialogueSpans(t *testing.T, out []byte) map[string]string {
	t.Helper()
	spans := map[string]string{}
	for _, line := range strings.Split(string(out), "\n") {
		body, ok := strings.CutPrefix(line, "Dialogue: ")
		if !ok {
			continue
		}
		f := strings.SplitN(body, ",", 10)
		if len(f) != 10 {
			t.Fatalf("Dialogue line has %d fields: %q", len(f), line)
		}
		spans[f[9]] = f[1] + "-" + f[2]
	}
	return spans
}

// TestBuildASSFileNoDurationEndsAtNextStart checks the end of a block without a
// duration: the start of the next block in playback order, the start of the
// last one plus assTailMs, and a block with a duration is never shortened.
func TestBuildASSFileNoDurationEndsAtNextStart(t *testing.T) {
	cases := []struct {
		name   string
		blocks []Block
		want   map[string]string
	}{
		{
			name: "ends at the next block's start",
			blocks: []Block{
				{StartMs: 1000, Data: []byte("1,0,Default,,0,0,0,,sign")},
				{StartMs: 4000, DurationMs: 1000, Data: []byte("2,0,Default,,0,0,0,,speech")},
			},
			want: map[string]string{"sign": "0:00:01.00-0:00:04.00", "speech": "0:00:04.00-0:00:05.00"},
		},
		{
			name: "next start is found by time, not by block order",
			blocks: []Block{
				{StartMs: 4000, DurationMs: 1000, Data: []byte("2,0,Default,,0,0,0,,speech")},
				{StartMs: 1000, Data: []byte("1,0,Default,,0,0,0,,sign")},
			},
			want: map[string]string{"sign": "0:00:01.00-0:00:04.00", "speech": "0:00:04.00-0:00:05.00"},
		},
		{
			name: "two duration-less blocks with the same start skip each other",
			blocks: []Block{
				{StartMs: 1000, Data: []byte("1,0,Default,,0,0,0,,a")},
				{StartMs: 1000, Data: []byte("2,0,Default,,0,0,0,,b")},
				{StartMs: 3000, DurationMs: 500, Data: []byte("3,0,Default,,0,0,0,,c")},
			},
			want: map[string]string{"a": "0:00:01.00-0:00:03.00", "b": "0:00:01.00-0:00:03.00", "c": "0:00:03.00-0:00:03.50"},
		},
		{
			name: "last duration-less block gets assTailMs",
			blocks: []Block{
				{StartMs: 1000, DurationMs: 500, Data: []byte("1,0,Default,,0,0,0,,a")},
				{StartMs: 2000, DurationMs: 500, Data: []byte("2,0,Default,,0,0,0,,b")},
				{StartMs: 8000, Data: []byte("3,0,Default,,0,0,0,,c")},
			},
			want: map[string]string{"a": "0:00:01.00-0:00:01.50", "b": "0:00:02.00-0:00:02.50", "c": "0:00:08.00-0:00:13.00"},
		},
		{
			name: "block with a duration keeps its end past a later start",
			blocks: []Block{
				{StartMs: 10000, DurationMs: 10000, Data: []byte("1,1,Sign,,0,0,0,,sign")},
				{StartMs: 12000, DurationMs: 2000, Data: []byte("2,0,Default,,0,0,0,,speech")},
			},
			want: map[string]string{"sign": "0:00:10.00-0:00:20.00", "speech": "0:00:12.00-0:00:14.00"},
		},
		{
			// Accepted tradeoff: a sign without a duration is cut at the start of the
			// speech line that overlaps it. Blocks with durations are never cut.
			name: "duration-less sign overlapped by speech ends at the speech start (accepted tradeoff)",
			blocks: []Block{
				{StartMs: 10000, Data: []byte("1,1,Sign,,0,0,0,,sign")},
				{StartMs: 12000, DurationMs: 2000, Data: []byte("2,0,Default,,0,0,0,,speech")},
			},
			want: map[string]string{"sign": "0:00:10.00-0:00:12.00", "speech": "0:00:12.00-0:00:14.00"},
		},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			out := BuildASSFile([]byte(testCodecPrivate), c.blocks)
			got := assDialogueSpans(t, out)
			if len(got) != len(c.want) {
				t.Fatalf("got %d events, want %d:\n%s", len(got), len(c.want), out)
			}
			for text, want := range c.want {
				if got[text] != want {
					t.Errorf("%s: span = %q, want %q", text, got[text], want)
				}
			}
		})
	}
}

// assTestCentiseconds parses an ASS H:MM:SS.cc timestamp, leading blanks
// allowed, into centiseconds.
func assTestCentiseconds(t *testing.T, s string) int64 {
	t.Helper()
	var h, m, sec, cs int64
	if _, err := fmt.Sscanf(strings.TrimSpace(s), "%d:%d:%d.%d", &h, &m, &sec, &cs); err != nil {
		t.Fatalf("timestamp %q: %v", s, err)
	}
	return ((h*60+m)*60+sec)*100 + cs
}

// TestBuildASSFileRoundTrip checks the output against the converter's own
// parser: strip the start and end times from each Dialogue line, put back the
// ReadOrder, and parseASSEvent must read back the original Text. Layer and Style
// are compared by splitting, since parseASSEvent keeps only ReadOrder and Text.
func TestBuildASSFileRoundTrip(t *testing.T) {
	blocks := []Block{
		{StartMs: 1000, DurationMs: 1500, Data: []byte(`1,0,Default,Ann,0,0,0,,Hi, there\Nsecond {\i1}line{\i0}`)},
		{StartMs: 4000, DurationMs: 900, Data: []byte(`2,1,Sign,,10,20,30,Banner,{\an8}top, edge`)},
		{StartMs: 6000, DurationMs: 0, Data: []byte(`3,0,Default,,0,0,0,,`)},
	}
	out := string(BuildASSFile([]byte(testCodecPrivate), blocks))
	lines := strings.Split(strings.TrimSuffix(out[len(testCodecPrivate):], "\n"), "\n")
	if len(lines) != len(blocks) {
		t.Fatalf("got %d events, want %d:\n%s", len(lines), len(blocks), out)
	}
	for i, line := range lines {
		body, ok := strings.CutPrefix(line, "Dialogue: ")
		if !ok {
			t.Fatalf("line %d lacks Dialogue prefix: %q", i, line)
		}
		fields := strings.SplitN(body, ",", 10)
		if len(fields) != 10 {
			t.Fatalf("line %d has %d fields, want 10: %q", i, len(fields), line)
		}
		// Block payload minus the timing, as the converter's parser expects: the
		// ReadOrder, then Layer, then Style..Text. Layer is fields[0] here and
		// Style..Text is fields[3:], with Start and End (fields[1:3]) dropped.
		orig := string(blocks[i].Data)
		stripped := strings.SplitN(orig, ",", 2)[0] + "," + fields[0] + "," + strings.Join(fields[3:], ",")
		ev, ok := parseASSEvent(stripped)
		if !ok {
			t.Fatalf("line %d did not parse: %q", i, stripped)
		}
		want, _ := parseASSEvent(orig)
		if ev.text != want.text {
			t.Errorf("event %d text = %q, want %q", i, ev.text, want.text)
		}
		if ev.readOrder != want.readOrder {
			t.Errorf("event %d readOrder = %d, want %d", i, ev.readOrder, want.readOrder)
		}
		origFields := strings.SplitN(orig, ",", 9)
		if fields[0] != origFields[1] {
			t.Errorf("event %d layer = %q, want %q", i, fields[0], origFields[1])
		}
		if fields[3] != origFields[2] {
			t.Errorf("event %d style = %q, want %q", i, fields[3], origFields[2])
		}
	}
}

// FuzzBuildASSFile checks that BuildASSFile never panics and that its output has
// the expected shape: the header comes first, and every event line has the
// Layer..Text fields. Text may hold commas, so the test counts at least ten
// fields after "Dialogue: ".
func FuzzBuildASSFile(f *testing.F) {
	f.Add([]byte(testCodecPrivate), []byte("1,0,Default,,0,0,0,,Hello\r\n"), int64(1000), int64(500))
	f.Add([]byte(nil), []byte(`0,0,Default,,0,0,0,,{\i1}x{\i0}\Nnext`), int64(0), int64(0))
	f.Add([]byte("[Script Info]\n"), []byte("Comment: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,n\n2,Marked=0,Default,,0,0,0,,a, b"), int64(-1), int64(math.MaxInt64))
	f.Fuzz(func(t *testing.T, codecPrivate, data []byte, startMs, durMs int64) {
		blocks := []Block{
			{StartMs: startMs, DurationMs: durMs, Data: data},
			{StartMs: 0, DurationMs: 1000, Data: data},
		}
		out := BuildASSFile(codecPrivate, blocks)
		header := assHeader(codecPrivate)
		if !strings.HasPrefix(string(out), header) {
			t.Fatalf("output does not start with the header %q:\n%q", header, out)
		}
		if strings.TrimSpace(string(codecPrivate)) == "" && !strings.HasPrefix(string(out), "[Script Info]") {
			t.Fatalf("empty CodecPrivate: output starts %q", out[:min(len(out), 20)])
		}
		for _, line := range strings.Split(string(out[len(header):]), "\n") {
			if line == "" {
				continue
			}
			body, ok := strings.CutPrefix(line, "Dialogue: ")
			if !ok {
				t.Fatalf("event line lacks Dialogue prefix: %q", line)
			}
			if n := len(strings.Split(body, ",")); n < 10 {
				t.Fatalf("event has %d fields, want >= 10: %q", n, line)
			}
		}
	})
}
