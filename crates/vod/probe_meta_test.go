package vod

// B1 oracle: ffprobe reads the same Matroska metadata Probe reports (title,
// tags, chapters, attachment names and types). ffprobe does not report
// attachment sizes, so those come from the committed sources in
// tests/corpus/src. ffprobe is an oracle only; without it the test skips.

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strings"
	"testing"
)

// metaFFprobe is the part of `ffprobe -show_format -show_chapters
// -show_streams -of json` the B1 oracle reads.
type metaFFprobe struct {
	Format struct {
		Tags map[string]string `json:"tags"`
	} `json:"format"`
	Chapters []struct {
		Start int64             `json:"start"` // nanoseconds (time_base 1/1e9)
		End   int64             `json:"end"`
		Tags  map[string]string `json:"tags"`
	} `json:"chapters"`
	Streams []struct {
		Index     int               `json:"index"`
		CodecType string            `json:"codec_type"`
		Tags      map[string]string `json:"tags"`
	} `json:"streams"`
}

func ffprobeMeta(t *testing.T, ffprobe, path string) *metaFFprobe {
	t.Helper()
	out, err := exec.Command(ffprobe, "-v", "error", "-show_format", "-show_chapters", "-show_streams",
		"-of", "json", path).Output()
	if err != nil {
		t.Fatalf("ffprobe %s: %v", path, err)
	}
	var m metaFFprobe
	if err := json.Unmarshal(out, &m); err != nil {
		t.Fatalf("ffprobe JSON: %v", err)
	}
	return &m
}

// metaPairs flattens a tag map into sorted "name=value" strings for comparison.
func metaPairs(m map[string]string, skip ...string) []string {
	var out []string
	for k, v := range m {
		skipped := false
		for _, s := range skip {
			if k == s {
				skipped = true
			}
		}
		if !skipped {
			out = append(out, k+"="+v)
		}
	}
	sort.Strings(out)
	return out
}

// metaItemPairs flattens the top-level SimpleTags of the tags aimed at track
// number (0 = whole file) into sorted "name=value" strings.
func metaItemPairs(tags []Tag, track int) []string {
	var out []string
	for _, tg := range tags {
		if tg.TrackNumber != track {
			continue
		}
		for _, it := range tg.Items {
			out = append(out, it.Name+"="+it.Value)
		}
	}
	sort.Strings(out)
	return out
}

func equalStrings(a, b []string) bool {
	if len(a) != len(b) {
		return false
	}
	for i := range a {
		if a[i] != b[i] {
			return false
		}
	}
	return true
}

func TestProbeMetaMatchesFFprobe(t *testing.T) {
	ffprobe, err := exec.LookPath("ffprobe")
	if err != nil {
		t.Skip("ffprobe not on PATH: the B1 metadata oracle needs it")
	}
	dir, err := filepath.Abs(filepath.Join("tests", "corpus", "files"))
	if err != nil {
		t.Fatal(err)
	}
	const name = "avc_aac_meta.mkv"
	if _, err := os.Stat(filepath.Join(dir, name)); err != nil {
		t.Skipf("corpus fixture %s missing (%v); run: make -C tests corpus", name, err)
	}
	srcDir, err := filepath.Abs(filepath.Join("tests", "corpus", "src"))
	if err != nil {
		t.Fatal(err)
	}

	e, err := New(Options{Root: dir})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	defer e.Close()
	ctx := context.Background()

	info, err := e.Probe(ctx, name)
	if err != nil {
		t.Fatalf("Probe: %v", err)
	}
	x := info.Extra
	if x == nil {
		t.Fatal("Extra is nil for a Matroska file")
	}
	want := ffprobeMeta(t, ffprobe, filepath.Join(dir, name))

	if got := want.Format.Tags["title"]; x.Title != got {
		t.Errorf("Title = %q, ffprobe %q", x.Title, got)
	}
	if got := want.Format.Tags["encoder"]; x.WritingApp != got {
		t.Errorf("WritingApp = %q, ffprobe encoder %q", x.WritingApp, got)
	}

	// Global tags: everything ffprobe reports at format level except the Info
	// strings (title, and encoder which is WritingApp).
	if got, have := metaPairs(want.Format.Tags, "title", "encoder"), metaItemPairs(x.Tags, 0); !equalStrings(got, have) {
		t.Errorf("global tags = %v, ffprobe %v", have, got)
	}

	// Per-stream tags: ffmpeg numbers tracks in stream order, so stream i is
	// Matroska TrackNumber i+1. Track-level fields (language, title) live in
	// Tracks, and attachment streams have a filename tag; both are excluded.
	for _, s := range want.Streams {
		if _, isAttachment := s.Tags["filename"]; isAttachment {
			continue
		}
		got := metaPairs(s.Tags, "language", "title")
		have := metaItemPairs(x.Tags, s.Index+1)
		if !equalStrings(got, have) {
			t.Errorf("stream %d (%s) tags = %v, ffprobe %v", s.Index, s.CodecType, have, got)
		}
	}
	if !containsPair(metaItemPairs(x.Tags, 2), "COMMENT=per-stream tag") {
		t.Errorf("audio track tags = %v, want COMMENT=per-stream tag", metaItemPairs(x.Tags, 2))
	}

	// Chapters: the first 1e6 ns is one millisecond.
	if len(x.Chapters) != len(want.Chapters) {
		t.Fatalf("chapters = %d, ffprobe %d", len(x.Chapters), len(want.Chapters))
	}
	for i, wc := range want.Chapters {
		gc := x.Chapters[i]
		if gc.StartMS != uint64(wc.Start/1000000) || gc.EndMS != uint64(wc.End/1000000) {
			t.Errorf("chapter %d = [%d,%d) ms, ffprobe [%d,%d) ns", i, gc.StartMS, gc.EndMS, wc.Start, wc.End)
		}
		if gc.Title != wc.Tags["title"] {
			t.Errorf("chapter %d title = %q, ffprobe %q", i, gc.Title, wc.Tags["title"])
		}
		if gc.Edition != 1 {
			t.Errorf("chapter %d edition = %d, want 1", i, gc.Edition)
		}
	}

	// Attachments: names and types from ffprobe, sizes from the sources.
	var wantAtt []string
	for _, s := range want.Streams {
		if fn, ok := s.Tags["filename"]; ok {
			wantAtt = append(wantAtt, fn)
		}
	}
	if len(x.Attachments) != len(wantAtt) {
		t.Fatalf("attachments = %d, ffprobe %d (%v)", len(x.Attachments), len(wantAtt), wantAtt)
	}
	for i, fn := range wantAtt {
		a := x.Attachments[i]
		var mime string
		for _, s := range want.Streams {
			if s.Tags["filename"] == fn {
				mime = s.Tags["mimetype"]
			}
		}
		st, err := os.Stat(filepath.Join(srcDir, fn))
		if err != nil {
			t.Fatalf("source for attachment %q: %v", fn, err)
		}
		if a.Index != i || a.Name != fn || a.MimeType != mime || a.SizeBytes != st.Size() {
			t.Errorf("attachment %d = %+v, want name %q mime %q size %d", i, a, fn, mime, st.Size())
		}
	}

	// ReadAttachment returns exactly the source bytes, and a bad index is
	// ErrNotFound.
	for i, fn := range wantAtt {
		rc, err := e.ReadAttachment(ctx, name, i)
		if err != nil {
			t.Fatalf("ReadAttachment(%d): %v", i, err)
		}
		got, err := io.ReadAll(rc)
		_ = rc.Close()
		if err != nil {
			t.Fatalf("read attachment %d: %v", i, err)
		}
		wantBytes, err := os.ReadFile(filepath.Join(srcDir, fn))
		if err != nil {
			t.Fatal(err)
		}
		if string(got) != string(wantBytes) {
			t.Errorf("attachment %d (%s): %d bytes differ from the %d-byte source", i, fn, len(got), len(wantBytes))
		}
	}
	for _, bad := range []int{len(wantAtt), -1} {
		if _, err := e.ReadAttachment(ctx, name, bad); !errors.Is(err, ErrNotFound) {
			t.Errorf("ReadAttachment(%d) error = %v, want ErrNotFound", bad, err)
		}
	}

	checkOtherCorpusMeta(t, ffprobe, e, dir, name)
}

func containsPair(pairs []string, want string) bool {
	for _, p := range pairs {
		if p == want {
			return true
		}
	}
	return false
}

// checkOtherCorpusMeta: every other Matroska/WebM fixture probes (Extra is
// non-nil and agrees with ffprobe on title, chapter count and attachment
// count), and MP4 and WebVTT fixtures leave Extra nil.
func checkOtherCorpusMeta(t *testing.T, ffprobe string, e *Engine, dir, skip string) {
	t.Helper()
	entries, err := os.ReadDir(dir)
	if err != nil {
		t.Fatal(err)
	}
	ctx := context.Background()
	for _, ent := range entries {
		name := ent.Name()
		if ent.IsDir() || name == skip {
			continue
		}
		ext := strings.ToLower(filepath.Ext(name))
		if ext != ".mkv" && ext != ".webm" && ext != ".mp4" && ext != ".vtt" {
			continue
		}
		t.Run(name, func(t *testing.T) {
			info, err := e.Probe(ctx, name)
			if err != nil {
				t.Fatalf("Probe: %v", err)
			}
			if ext == ".mp4" || ext == ".vtt" {
				if info.Extra != nil {
					t.Errorf("Extra = %+v for a %s file, want nil", info.Extra, ext)
				}
				return
			}
			if info.Extra == nil {
				t.Fatal("Extra is nil for a Matroska/WebM file")
			}
			want := ffprobeMeta(t, ffprobe, filepath.Join(dir, name))
			if got := want.Format.Tags["title"]; info.Extra.Title != got {
				t.Errorf("Title = %q, ffprobe %q", info.Extra.Title, got)
			}
			if len(info.Extra.Chapters) != len(want.Chapters) {
				t.Errorf("chapters = %d, ffprobe %d", len(info.Extra.Chapters), len(want.Chapters))
			}
			att := 0
			for _, s := range want.Streams {
				if _, ok := s.Tags["filename"]; ok {
					att++
				}
			}
			if len(info.Extra.Attachments) != att {
				t.Errorf("attachments = %d, ffprobe %d", len(info.Extra.Attachments), att)
			}
		})
	}
}
