package httpx

// Task B1a engine tests: hold the cue extraction, its bounds, and the phase-a
// decision that embedded MKV subtitle tracks never enter the served track set.

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"sync"
	"testing"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/subtitles"
)

const engineSubtitleSRT = `1
00:00:00,500 --> 00:00:02,000
Hello <i>world</i> & friends

2
00:00:02,500 --> 00:00:04,000
Second cue
`

const engineSubtitleASS = `[Script Info]
ScriptType: v4.00+
PlayResX: 640
PlayResY: 360

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Arial,16,&Hffffff,&Hffffff,&H0,&H0,0,0,0,0,100,100,0,0,1,1,0,2,10,10,10,0

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.50,0:00:02.00,Default,,0,0,0,,{\i1}Italic{\i0}\Nnext line
Dialogue: 0,0:00:02.50,0:00:04.00,Default,,0,0,0,,{\an8}Top
`

const engineSubtitleVTT = `WEBVTT

00:00:00.600 --> 00:00:02.100
WebVTT cue one

00:00:02.600 --> 00:00:04.000
WebVTT cue two
`

// subtitleMKVFixture writes an MKV with h264+aac and two SRT tracks (eng,
// jpn forced), one ASS and one WebVTT track into dir, returning its name.
func subtitleMKVFixture(t *testing.T, dir string) string {
	t.Helper()
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	write := func(name, content string) string {
		path := filepath.Join(dir, name)
		if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
		return path
	}
	en := write("en.srt", engineSubtitleSRT)
	jp := write("jp.srt", strings.Replace(engineSubtitleSRT, "Hello", "Konnichiwa", 1))
	ass := write("a.ass", engineSubtitleASS)
	vtt := write("w.vtt", engineSubtitleVTT)
	out := filepath.Join(dir, "subs.mkv")
	cmd := exec.Command(ffmpeg, "-v", "error", "-y",
		"-f", "lavfi", "-i", "testsrc=size=320x180:rate=25:duration=4",
		"-f", "lavfi", "-i", "sine=frequency=440:duration=4",
		"-i", en, "-i", jp, "-i", ass, "-i", vtt,
		"-map", "0:v", "-map", "1:a", "-map", "2:s", "-map", "3:s", "-map", "4:s", "-map", "5:s",
		"-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac",
		"-c:s:0", "srt", "-c:s:1", "srt", "-c:s:2", "ass", "-c:s:3", "webvtt",
		"-metadata:s:s:0", "language=eng",
		"-metadata:s:s:1", "language=jpn",
		"-disposition:s:1", "forced",
		"-metadata:s:s:2", "language=eng", "-metadata:s:s:2", "title=Styled",
		"-metadata:s:s:3", "language=eng", "-metadata:s:s:3", "title=Web",
		out)
	if output, err := cmd.CombinedOutput(); err != nil {
		t.Skipf("ffmpeg cannot mux the subtitle fixture (%v): %s", err, output)
	}
	return filepath.Base(out)
}

func TestExtractSubtitleDocsFromMKV(t *testing.T) {
	dir := t.TempDir()
	name := subtitleMKVFixture(t, dir)
	engine, err := NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	asset, release, err := engine.loadAssetLease(context.Background(), name)
	if err != nil {
		t.Fatalf("cold load: %v", err)
	}
	defer release()

	if len(asset.Tracks) != 6 {
		t.Fatalf("tracks = %d, want 6 (video, audio, 4 subtitle)", len(asset.Tracks))
	}
	if len(asset.SubDocs) != 4 {
		t.Fatalf("docs = %d, want 4 (2 SRT, ASS, WebVTT): %+v", len(asset.SubDocs), asset.SubDocs)
	}
	for idx := 2; idx <= 5; idx++ {
		if asset.SubDocs[idx] == nil {
			t.Fatalf("track %d has no document", idx)
		}
	}

	srt := asset.SubDocs[2]
	if len(srt.Cues) != 2 {
		t.Fatalf("SRT cues = %d, want 2", len(srt.Cues))
	}
	if srt.Header != subtitles.DocHeader {
		t.Errorf("header = %q", srt.Header)
	}
	if c := srt.Cues[0]; c.StartMs != 500 || c.EndMs != 2000 ||
		!strings.Contains(c.Tail, "Hello <i>world</i> &amp; friends") {
		t.Errorf("SRT cue 0 = %+v", c)
	}
	if c := srt.Cues[1]; c.StartMs != 2500 || c.EndMs != 4000 || !strings.Contains(c.Tail, "Second cue") {
		t.Errorf("SRT cue 1 = %+v", c)
	}
	if srt.DurationMs != 4000 {
		t.Errorf("SRT duration = %d, want 4000", srt.DurationMs)
	}

	ass := asset.SubDocs[4]
	if len(ass.Cues) != 2 {
		t.Fatalf("ASS cues = %d, want 2", len(ass.Cues))
	}
	if c := ass.Cues[0]; !strings.Contains(c.Tail, "<i>Italic</i>") || !strings.Contains(c.Tail, "\nnext line") {
		t.Errorf("ASS cue 0 = %+v", c)
	}
	if c := ass.Cues[1]; !strings.HasPrefix(c.Tail, " line:10%\nTop") {
		t.Errorf("ASS cue 1 (an8) = %+v", c)
	}

	vtt := asset.SubDocs[5]
	if len(vtt.Cues) != 2 || !strings.Contains(vtt.Cues[0].Tail, "WebVTT cue one") {
		t.Errorf("WebVTT doc = %+v", vtt)
	}

	// Language/title/forced reach the track list for Probe.
	subs := 0
	for i := range asset.Tracks {
		if asset.Tracks[i].MediaInfo.MediaType != media.MediaTypeSubtitle {
			continue
		}
		subs++
	}
	if subs != 4 {
		t.Fatalf("subtitle tracks = %d, want 4", subs)
	}
}

// TestEmbeddedSubtitleTracksServedPerManifest pins the phase-B1b serving
// decision (it supersedes phase B1a's "never served"): the master and the DASH
// manifest list every convertible subtitle track, while an A/V media playlist
// keeps its A/V-only set (the subtitle rendition is index-tN.m3u8).
func TestEmbeddedSubtitleTracksServedPerManifest(t *testing.T) {
	dir := t.TempDir()
	name := subtitleMKVFixture(t, dir)
	engine, err := NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	asset, release, err := engine.loadAssetLease(context.Background(), name)
	if err != nil {
		t.Fatalf("cold load: %v", err)
	}
	defer release()

	// Manifest requests list the video, audio and all four convertible
	// subtitle tracks (2 SRT, ASS, WebVTT).
	for _, uri := range []string{
		"/hls/" + name + "/master.m3u8",
		"/dash/" + name + "/manifest.mpd",
	} {
		route, err := ParseRoute(uri)
		if err != nil {
			t.Fatalf("%s: %v", uri, err)
		}
		tracks, err := engine.ServeTracks(route, asset)
		if err != nil {
			t.Fatalf("%s: ServeTracks: %v", uri, err)
		}
		subs := 0
		for _, tr := range tracks {
			if tr.MediaInfo.MediaType == media.MediaTypeSubtitle {
				subs++
			}
		}
		if subs != 4 {
			t.Fatalf("%s: served %d subtitle tracks, want 4", uri, subs)
		}
		if len(tracks) != 6 {
			t.Fatalf("%s: served %d tracks, want 6", uri, len(tracks))
		}
	}

	// An A/V media playlist keeps its two tracks: subtitles are their own
	// rendition (index-tN.m3u8), not part of the muxed segment stream.
	route, err := ParseRoute("/hls/" + name + "/index-v1-a1.m3u8")
	if err != nil {
		t.Fatal(err)
	}
	tracks, err := engine.ServeTracks(route, asset)
	if err != nil {
		t.Fatalf("index-v1-a1: ServeTracks: %v", err)
	}
	if len(tracks) != 2 {
		t.Fatalf("index-v1-a1: served %d tracks, want the video and audio tracks", len(tracks))
	}
	for _, tr := range tracks {
		if tr.MediaInfo.MediaType == media.MediaTypeSubtitle {
			t.Fatalf("index-v1-a1: served a subtitle track")
		}
	}
}

// memIndexStore is a minimal IndexStore over a map, enough to prove that a
// warm start rebuilds the subtitle documents from the blob instead of the
// clusters.
type memIndexStore struct {
	mu sync.Mutex
	m  map[string][]byte
}

func (s *memIndexStore) Get(_ context.Context, id, version string) ([]byte, bool, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	b, ok := s.m[id+"\x00"+version]
	return b, ok, nil
}

func (s *memIndexStore) Put(_ context.Context, id, version, _ string, blob []byte) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.m[id+"\x00"+version] = blob
	return nil
}

// TestIndexWarmStartCarriesSubtitleDocs is the "a warm start needs no cue
// extraction" contract: the second engine serves the same track tables and the
// same converted documents from the stored blob.
func TestIndexWarmStartCarriesSubtitleDocs(t *testing.T) {
	dir := t.TempDir()
	name := subtitleMKVFixture(t, dir)
	store := &memIndexStore{m: map[string][]byte{}}

	cold, err := NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	cold.SetIndexStore(store)
	coldAsset, releaseCold, err := cold.loadAssetLease(context.Background(), name)
	if err != nil {
		t.Fatalf("cold load: %v", err)
	}
	cold.FlushIndexWrites()
	releaseCold()

	warm, err := NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	warm.SetIndexStore(store)
	warmAsset, releaseWarm, err := warm.loadAssetLease(context.Background(), name)
	if err != nil {
		t.Fatalf("warm load: %v", err)
	}
	defer releaseWarm()

	if hits, _ := warm.IndexStats(); hits != 1 {
		t.Fatalf("warm index hits = %d, want 1", hits)
	}
	if !reflect.DeepEqual(coldAsset.Tracks, warmAsset.Tracks) {
		t.Fatal("warm track tables differ from the cold parse")
	}
	if !reflect.DeepEqual(coldAsset.SubDocs, warmAsset.SubDocs) {
		t.Fatalf("warm subtitle docs differ from the cold parse:\ncold: %+v\nwarm: %+v",
			coldAsset.SubDocs, warmAsset.SubDocs)
	}
}

// TestExtractSubtitleDocsBounds covers the cap and error paths with a
// fabricated file and track tables, which need no ffmpeg.
func TestExtractSubtitleDocsBounds(t *testing.T) {
	dir := t.TempDir()
	payload := []byte("1,0,Default,,0,0,0,,one")
	path := filepath.Join(dir, "payload.bin")
	if err := os.WriteFile(path, payload, 0o644); err != nil {
		t.Fatal(err)
	}
	f, err := os.Open(path)
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()

	sub := func(codec media.CodecID, blocks ...media.SubtitleBlock) media.Track {
		return media.Track{
			MediaInfo:      media.MediaInfo{MediaType: media.MediaTypeSubtitle, CodecID: codec},
			SubtitleBlocks: blocks,
		}
	}
	one := media.SubtitleBlock{Offset: 0, Size: uint32(len(payload)), StartMS: 100, DurationMS: 900}

	many := make([]media.SubtitleBlock, subtitles.MaxCues+1)
	for i := range many {
		many[i] = one
	}
	big := []media.SubtitleBlock{{Offset: 0, Size: subtitles.MaxCueBytes + 1}}

	truncated := sub(media.CodecASS, one)
	truncated.SubtitleTruncated = true

	tracks := []media.Track{
		sub(media.CodecSRT, one),     // converted
		sub(media.CodecPGS, one),     // image based: listed, never converted
		truncated,                    // reader hit its block cap
		sub(media.CodecSRT, many...), // over the cue cap
		sub(media.CodecSRT, big...),  // over the byte cap
		sub(media.CodecSRT, media.SubtitleBlock{Offset: 1 << 20, Size: 8}), // read error
	}
	engine := &Engine{}
	docs := engine.extractSubtitleDocs(f, "fabricated", tracks)
	if len(docs) != 1 {
		t.Fatalf("docs = %d, want 1 (only the first track is convertible): %+v", len(docs), docs)
	}
	doc := docs[0]
	if doc == nil || len(doc.Cues) != 1 || !strings.Contains(doc.Cues[0].Tail, "one") {
		t.Fatalf("converted doc = %+v", doc)
	}
	if doc.Cues[0].StartMs != 100 || doc.Cues[0].EndMs != 1000 {
		t.Errorf("cue timing = %d..%d, want 100..1000", doc.Cues[0].StartMs, doc.Cues[0].EndMs)
	}
}
