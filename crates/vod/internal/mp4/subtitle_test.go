package mp4

// Task B1c: ISO BMFF text tracks. The corpus fixture is decoded by the real
// parser (no ffmpeg needed); a separate ffmpeg-generated file covers the
// title/udta path. The 4CC mutation test proves the other text sample entries
// are recognised (listed) but get no cue table, so they are never served.

import (
	"bytes"
	"os"
	"os/exec"
	"path/filepath"
	"testing"

	"github.com/kownip/vod/internal/media"
)

func corpusSubtitleMP4(t *testing.T) []byte {
	t.Helper()
	data, err := os.ReadFile(filepath.Join("..", "..", "tests", "corpus", "files", "avc_aac_movtext.mp4"))
	if err != nil {
		t.Skipf("corpus fixture missing: %v", err)
	}
	return data
}

func parseMP4Data(t *testing.T, data []byte) []media.Track {
	t.Helper()
	tracks, err := ParseFile(data, ParseOptions{})
	if err != nil {
		t.Fatalf("ParseFile: %v", err)
	}
	return tracks.Tracks
}

func subtitleTracksOf(tracks []media.Track) []media.Track {
	var out []media.Track
	for i := range tracks {
		if tracks[i].MediaInfo.MediaType == media.MediaTypeSubtitle {
			out = append(out, tracks[i])
		}
	}
	return out
}

func TestMovTextTracksFromCorpusMP4(t *testing.T) {
	tracks := parseMP4Data(t, corpusSubtitleMP4(t))
	if len(tracks) != 4 {
		t.Fatalf("tracks = %d, want video, audio and two mov_text", len(tracks))
	}
	subs := subtitleTracksOf(tracks)
	if len(subs) != 2 {
		t.Fatalf("subtitle tracks = %d, want 2", len(subs))
	}

	want := []struct {
		lang      string
		index     uint32
		trackID   uint32
		duration  uint32
		title     string
		label     string
		textStart []uint32
		textDur   []uint32
	}{
		{
			lang: "eng", index: 0, trackID: 3, duration: 11500,
			label:     "eng",
			textStart: []uint32{500, 3000, 6000, 9500},
			textDur:   []uint32{1500, 2000, 2000, 2000},
		},
		{
			lang: "jpn", index: 1, trackID: 4, duration: 9000,
			label:     "jpn",
			textStart: []uint32{1000, 7000},
			textDur:   []uint32{1500, 2000},
		},
	}
	data := corpusSubtitleMP4(t)
	for i, w := range want {
		tr := subs[i]
		info := tr.MediaInfo
		if info.CodecID != media.CodecMovText {
			t.Errorf("track %d codec = %d, want CodecMovText", i, info.CodecID)
		}
		if info.Tags.LangStr != w.lang {
			t.Errorf("track %d language = %q, want %q", i, info.Tags.LangStr, w.lang)
		}
		// ffmpeg's stock handler name is not a title.
		if info.Tags.Title != w.title {
			t.Errorf("track %d title = %q, want %q", i, info.Tags.Title, w.title)
		}
		if info.Tags.Label != w.label {
			t.Errorf("track %d label = %q, want %q", i, info.Tags.Label, w.label)
		}
		if tr.Index != w.index || info.TrackID != w.trackID {
			t.Errorf("track %d index/trackID = %d/%d, want %d/%d",
				i, tr.Index, info.TrackID, w.index, w.trackID)
		}
		if info.DurationMillis != w.duration {
			t.Errorf("track %d duration = %d, want %d", i, info.DurationMillis, w.duration)
		}
		if len(tr.Frames) != 0 || tr.FrameCount != 0 || tr.TotalFramesSize != 0 {
			t.Errorf("track %d carries a frame/GOP table; subtitle samples belong in SubtitleBlocks", i)
		}
		if tr.SubtitleTruncated {
			t.Errorf("track %d unexpectedly truncated", i)
		}

		// The sample table includes the empty gap samples; only the text
		// samples (size > 2) are cues.
		var starts, durs []uint32
		textPayloads := 0
		for _, b := range tr.SubtitleBlocks {
			if b.Offset+uint64(b.Size) > uint64(len(data)) {
				t.Fatalf("track %d block range %d+%d past EOF %d", i, b.Offset, b.Size, len(data))
			}
			if b.Size <= 2 {
				continue
			}
			starts = append(starts, b.StartMS)
			durs = append(durs, b.DurationMS)
			payload := data[b.Offset : b.Offset+uint64(b.Size)]
			if len(payload) < 2 || int(payload[0])<<8|int(payload[1]) > len(payload)-2 {
				t.Errorf("track %d text sample at %d has no valid 2-byte length prefix: %x",
					i, b.StartMS, payload)
			}
			textPayloads++
		}
		if textPayloads != len(w.textStart) {
			t.Errorf("track %d text samples = %d, want %d", i, textPayloads, len(w.textStart))
		}
		if len(starts) != len(w.textStart) {
			t.Fatalf("track %d cue starts = %v, want %v", i, starts, w.textStart)
		}
		for j := range w.textStart {
			if starts[j] != w.textStart[j] || durs[j] != w.textDur[j] {
				t.Errorf("track %d sample %d = start %d dur %d, want %d/%d",
					i, j, starts[j], durs[j], w.textStart[j], w.textDur[j])
			}
		}
	}

	// The first non-empty English sample is "Hello & welcome" plus a styl
	// atom (the italic styling the task does not convert).
	first := subs[0].SubtitleBlocks[1] // block 0 is the empty 0-0.5 s gap sample
	payload := data[first.Offset : first.Offset+uint64(first.Size)]
	if !bytes.Contains(payload, []byte("Hello & welcome")) {
		t.Errorf("first English payload = %x, want it to contain %q", payload, "Hello & welcome")
	}
	if !bytes.Contains(payload, []byte("styl")) {
		t.Errorf("first English payload has no styl modifier: %x", payload)
	}
}

// TestTextSampleEntriesAreRecognisedButNotConverted mutates the corpus file's
// sample entry 4CC: the track must still parse and be listable, but only tx3g
// gets a cue table (the others are recognised, unservable formats).
func TestTextSampleEntriesAreRecognisedButNotConverted(t *testing.T) {
	base := corpusSubtitleMP4(t)
	cases := []struct {
		fourcc string
		codec  media.CodecID
	}{
		{"wvtt", media.CodecWebVTT},
		{"stpp", media.CodecTTML},
		{"c608", media.CodecCEA608},
		{"c708", media.CodecCEA608},
	}
	for _, tc := range cases {
		tc := tc
		t.Run(tc.fourcc, func(t *testing.T) {
			data := bytes.ReplaceAll(base, []byte("tx3g"), []byte(tc.fourcc))
			if bytes.Equal(data, base) {
				t.Fatal("fixture has no tx3g sample entry to mutate")
			}
			tracks := parseMP4Data(t, data)
			subs := subtitleTracksOf(tracks)
			if len(subs) != 2 {
				t.Fatalf("subtitle tracks = %d, want 2", len(subs))
			}
			for i := range subs {
				info := subs[i].MediaInfo
				if info.CodecID != tc.codec {
					t.Errorf("track %d codec = %d, want %d", i, info.CodecID, tc.codec)
				}
				if len(subs[i].SubtitleBlocks) != 0 {
					t.Errorf("track %d got %d cue blocks; only tx3g is converted",
						i, len(subs[i].SubtitleBlocks))
				}
				if subs[i].MediaInfo.Tags.LangStr == "" {
					t.Errorf("track %d language was lost", i)
				}
			}
		})
	}
}

// TestMovTextTitleFromUDTA covers the title path: ffmpeg writes
// -metadata:s:s:0 title=... as trak/udta/name, which Probe reports as Title
// (and which the HLS/DASH builders use as the rendition label).
func TestMovTextTitleFromUDTA(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	dir := t.TempDir()
	srt := filepath.Join(dir, "en.srt")
	if err := os.WriteFile(srt, []byte("1\n00:00:00,500 --> 00:00:02,000\nHello\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	out := filepath.Join(dir, "titled.mp4")
	cmd := exec.Command(ffmpeg, "-v", "error", "-y",
		"-f", "lavfi", "-i", "testsrc=size=160x90:rate=25:duration=3",
		"-f", "lavfi", "-i", "sine=frequency=440:duration=3",
		"-i", srt,
		"-map", "0:v", "-map", "1:a", "-map", "2:s",
		"-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac",
		"-c:s", "mov_text",
		"-metadata:s:s:0", "language=eng", "-metadata:s:s:0", "title=English",
		out)
	if output, err := cmd.CombinedOutput(); err != nil {
		t.Skipf("ffmpeg cannot mux the titled fixture (%v): %s", err, output)
	}
	data, err := os.ReadFile(out)
	if err != nil {
		t.Fatal(err)
	}
	subs := subtitleTracksOf(parseMP4Data(t, data))
	if len(subs) != 1 {
		t.Fatalf("subtitle tracks = %d, want 1", len(subs))
	}
	if got := subs[0].MediaInfo.Tags.Title; got != "English" {
		t.Errorf("title = %q, want %q (trak/udta/name)", got, "English")
	}
	if got := subs[0].MediaInfo.Tags.Label; got != "English" {
		t.Errorf("label = %q, want the title %q", got, "English")
	}
}
