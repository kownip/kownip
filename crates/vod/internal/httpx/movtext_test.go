package httpx

// Task B1c engine tests: ISO BMFF mov_text (tx3g) tracks are converted at
// load exactly like Matroska text subtitles, and the same SRT in either
// container produces the same cue set. Fixtures are built with ffmpeg and
// skipped when it is missing.

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/source"
)

const movTextSRTEnglish = `1
00:00:00,500 --> 00:00:02,000
Hello world

2
00:00:02,500 --> 00:00:04,000
Second cue
`

const movTextSRTJapanese = `1
00:00:01,000 --> 00:00:02,500
Konnichiwa
`

// movTextPair builds the same H.264+AAC media and the same two text tracks
// twice: an MP4 with mov_text (tx3g) samples and a Matroska with SRT blocks.
func movTextPair(t *testing.T) (dir, mp4Name, mkvName string) {
	t.Helper()
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	dir = t.TempDir()
	write := func(name, content string) string {
		path := filepath.Join(dir, name)
		if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
		return path
	}
	en := write("en.srt", movTextSRTEnglish)
	jp := write("jp.srt", movTextSRTJapanese)

	base := []string{"-v", "error", "-y",
		"-f", "lavfi", "-i", "testsrc=size=320x180:rate=25:duration=4",
		"-f", "lavfi", "-i", "sine=frequency=440:duration=4",
		"-i", en, "-i", jp,
		"-map", "0:v", "-map", "1:a", "-map", "2:s", "-map", "3:s",
		"-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac",
		"-metadata:s:s:0", "language=eng",
		"-metadata:s:s:1", "language=jpn",
	}
	mp4 := filepath.Join(dir, "subs.mp4")
	args := append(append([]string(nil), base...),
		"-c:s", "mov_text",
		"-disposition:s:0", "default", "-disposition:s:1", "forced",
		mp4)
	if output, err := exec.Command(ffmpeg, args...).CombinedOutput(); err != nil {
		t.Skipf("ffmpeg cannot mux the mov_text fixture (%v): %s", err, output)
	}
	mkv := filepath.Join(dir, "subs.mkv")
	args = append(append([]string(nil), base...),
		"-c:s", "srt",
		"-disposition:s:0", "default", "-disposition:s:1", "forced",
		mkv)
	if output, err := exec.Command(ffmpeg, args...).CombinedOutput(); err != nil {
		t.Skipf("ffmpeg cannot mux the SRT fixture (%v): %s", err, output)
	}
	return dir, "subs.mp4", "subs.mkv"
}

func TestExtractMovTextDocsFromMP4(t *testing.T) {
	dir, mp4Name, mkvName := movTextPair(t)
	engine, err := NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	defer engine.Close()

	load := func(name string) (*Asset, func()) {
		t.Helper()
		asset, release, err := engine.loadAssetLease(context.Background(), name)
		if err != nil {
			t.Fatalf("%s: cold load: %v", name, err)
		}
		return asset, release
	}

	mp4, releaseMP4 := load(mp4Name)
	defer releaseMP4()
	if len(mp4.Tracks) != 4 {
		t.Fatalf("MP4 tracks = %d, want video, audio and 2 mov_text", len(mp4.Tracks))
	}
	if len(mp4.SubDocs) != 2 {
		t.Fatalf("MP4 docs = %d, want 2: %+v", len(mp4.SubDocs), mp4.SubDocs)
	}
	for i := range mp4.Tracks {
		if mp4.Tracks[i].MediaInfo.MediaType != media.MediaTypeSubtitle {
			continue
		}
		if got := mp4.Tracks[i].MediaInfo.CodecID; got != media.CodecMovText {
			t.Errorf("track %d codec = %d, want CodecMovText", i, got)
		}
		if mp4.SubDocs[i] == nil {
			t.Errorf("track %d has no converted document", i)
		}
		// The captured payloads were only needed for the conversion.
		if len(mp4.Tracks[i].SubtitlePayloads) != 0 {
			t.Errorf("track %d retained %d subtitle payloads in the cached asset",
				i, len(mp4.Tracks[i].SubtitlePayloads))
		}
	}

	eng := mp4.SubDocs[2]
	if len(eng.Cues) != 2 {
		t.Fatalf("English cues = %d, want 2: %+v", len(eng.Cues), eng.Cues)
	}
	if c := eng.Cues[0]; c.StartMs != 500 || c.EndMs != 2000 || c.Tail != "\nHello world\n\n" {
		t.Errorf("English cue 0 = %+v", c)
	}
	if c := eng.Cues[1]; c.StartMs != 2500 || c.EndMs != 4000 || c.Tail != "\nSecond cue\n\n" {
		t.Errorf("English cue 1 = %+v", c)
	}
	jpn := mp4.SubDocs[3]
	if len(jpn.Cues) != 1 || jpn.Cues[0].StartMs != 1000 || !strings.Contains(jpn.Cues[0].Tail, "Konnichiwa") {
		t.Errorf("Japanese doc = %+v", jpn)
	}

	// Cross-container: the same SRT through Matroska must yield the same cue
	// set. The source text has no markup and no entities, which is the case
	// both containers preserve exactly (tx3g styling atoms are not converted,
	// by design).
	mkv, releaseMKV := load(mkvName)
	defer releaseMKV()
	if len(mkv.SubDocs) != 2 {
		t.Fatalf("MKV docs = %d, want 2", len(mkv.SubDocs))
	}
	for _, idx := range []int{2, 3} {
		if !reflect.DeepEqual(mkv.SubDocs[idx], mp4.SubDocs[idx]) {
			t.Errorf("track %d: MP4 and MKV documents differ\nmp4: %+v\nmkv: %+v",
				idx, mp4.SubDocs[idx], mkv.SubDocs[idx])
		}
	}
}
