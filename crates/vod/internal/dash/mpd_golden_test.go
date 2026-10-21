package dash

// Golden evidence for the DASH MPD writer.
//
// Gate 1: the files in testdata/*.mpd are raw bytes curled from the live
// reference (no HTTP server exists in this repo yet, so the gate runs on
// rendered bytes). TestGoldenMPDs renders the same manifests from
// hand-reconstructed inputs and asserts byte-equality modulo the absolute-URL
// prefix. Every input value below is read off the reference's own output
// (the recorded MPD plus tests/goldens/reference/<file>/dash.json); the
// table comments cite the source of each number.
//
// Gate 2+3: TestGoldenCrossCheck expands the rendered SegmentTemplate URLs
// and asserts they match the reference's per-segment init/media URLs from
// dash.json character for character, along with segment counts.
//
// Normalisation: only the absolute-URL prefix is replaced, per file:
//   avc_aac.mp4        http://127.0.0.1:8001/local/dash/content/avc_aac.mp4/
//   avc_aac_2audio.mp4 http://127.0.0.1:8001/local/dash/content/avc_aac_2audio.mp4/
//   avc_ac3.mp4        http://127.0.0.1:8001/local/dash/content/avc_ac3.mp4/
//   vp9_opus.mp4       http://127.0.0.1:8001/local/dash/content/vp9_opus.mp4/
//   vp9_opus.mkv       http://127.0.0.1:8002/local/dash/content/vp9_opus.mkv/
// The reference config emits SegmentTimeline only, so Template/List cannot
// be recorded from it; they are pinned against the C format strings in
// mpd_test.go instead.

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/media"
)

type goldenDef struct {
	file   string // testdata/<file>, raw recorded bytes
	prefix string // absolute-URL prefix normalised to {BASE}/
	input  Input
}

// Inputs below are post-update_timescale values
// (ngx_http_vod_update_track_timescale, ngx_http_vod_module.c:2676):
// timescale 90000, min_frame_duration in 90kHz units. DurationMillis values
// come from the recorded <S> runs (4000ms segments); bitrates, codec names,
// dimensions and sample rates from the recorded Representation attributes.
func goldenInputs() []goldenDef {
	avcVideo := func(bitrate uint32, durMillis uint32) Track {
		return videoTrack(media.CodecAVC, "avc1.42c01e", bitrate, durMillis, 3000, 640, 360, 0)
	}
	aacAudio := func(bitrate uint32, durMillis uint32, index uint32) Track {
		return audioTrack(media.CodecAAC, "mp4a.40.2", bitrate, durMillis, 48000, index)
	}
	return []goldenDef{
		{
			file:   "avc_aac.mp4.mpd",
			prefix: "http://127.0.0.1:8001/local/dash/content/avc_aac.mp4/",
			input: singleClipInput([]Track{
				avcVideo(2001238, 12000),
				aacAudio(128089, 12021, 0),
			}, 12021),
		},
		{
			// multi-audio: two labeled renditions survive dedup (bitrates
			// differ by 31289 > 4096 and labels differ) and split into two
			// adaptation sets (multi-audio grouping)
			file:   "avc_aac_2audio.mp4.mpd",
			prefix: "http://127.0.0.1:8001/local/dash/content/avc_aac_2audio.mp4/",
			input: func() Input {
				v := avcVideo(2001238, 12000)
				a1 := aacAudio(127531, 12021, 0)
				a1.Info.Tags.LangStr = "en"
				a1.Info.Tags.Label = "English"
				a2 := aacAudio(96242, 12021, 1)
				a2.Info.Tags.LangStr = "de"
				a2.Info.Tags.Label = "Deutsch"
				return singleClipInput([]Track{v, a1, a2}, 12021)
			}(),
		},
		{
			// AC-3 audio: exact 12.000s, no trailing partial segment
			file:   "avc_ac3.mp4.mpd",
			prefix: "http://127.0.0.1:8001/local/dash/content/avc_ac3.mp4/",
			input: singleClipInput([]Track{
				avcVideo(2001238, 12000),
				audioTrack(media.CodecAC3, "ac-3", 192000, 12000, 48000, 0),
			}, 12000),
		},
		{
			// WebM path from an MP4 source (CONTEXT.md 8.2): mimeType
			// video/webm + audio/webm, .webm templates, no lang/label on
			// the MP4-demuxer side (und maps to empty there)
			file:   "vp9_opus.mp4.mpd",
			prefix: "http://127.0.0.1:8001/local/dash/content/vp9_opus.mp4/",
			input: func() Input {
				v := videoTrack(media.CodecVP9, "vp9", 332705, 12000, 3000, 640, 360, 0)
				a := audioTrack(media.CodecOpus, "opus", 122385, 12007, 48000, 0)
				return singleClipInput([]Track{v, a}, 12007)
			}(),
		},
		{
			// WebM path from an MKV source: 33ms frames quantise to 2970
			// ticks at 90kHz, hence frameRate 1000/33; the MKV demuxer
			// reports und/und language labels, hence lang/label attributes
			file:   "vp9_opus.mkv.mpd",
			prefix: "http://127.0.0.1:8002/local/dash/content/vp9_opus.mkv/",
			input: func() Input {
				v := videoTrack(media.CodecVP9, "vp9", 327529, 12008, 2970, 640, 360, 0)
				a := audioTrack(media.CodecOpus, "opus", 122560, 12008, 48000, 0)
				a.Info.Tags.LangStr = "und"
				a.Info.Tags.Label = "und"
				return singleClipInput([]Track{v, a}, 12008)
			}(),
		},
	}
}

func normalise(haystack, prefix string) string {
	return strings.ReplaceAll(haystack, prefix, "{BASE}/")
}

func TestGoldenMPDs(t *testing.T) {
	for _, g := range goldenInputs() {
		t.Run(g.file, func(t *testing.T) {
			raw, err := os.ReadFile(filepath.Join("testdata", g.file))
			if err != nil {
				t.Fatal(err)
			}
			got, err := BuildMPD(DefaultConfig(), testSegConf(), "{BASE}/", g.input)
			if err != nil {
				t.Fatal(err)
			}
			want := normalise(string(raw), g.prefix)
			if got != want {
				t.Errorf("byte mismatch for %s (normalised prefix %q):\n--- got ---\n%s\n--- want ---\n%s",
					g.file, g.prefix, got, want)
			}
		})
	}
}

// dashJSON mirrors the recorded shape in
// tests/goldens/reference/<fixture>/dash.json (captured independently of
// the MPD text, so agreement is real evidence).
type dashJSON struct {
	Representations []struct {
		ID           string `json:"id"`
		InitURL      string `json:"init_url"`
		SegmentCount int    `json:"segment_count"`
		Segments     []struct {
			URL string `json:"url"`
		} `json:"segments"`
	} `json:"representations"`
}

// extractTemplates pulls the (media, initialization) template pair of every
// SegmentTemplate in document order.
func extractTemplates(t *testing.T, mpd string) [][2]string {
	t.Helper()
	var out [][2]string
	rest := mpd
	for {
		mi := strings.Index(rest, "media=\"")
		if mi < 0 {
			break
		}
		rest = rest[mi+len("media=\""):]
		end := strings.Index(rest, "\"")
		if end < 0 {
			t.Fatal("unterminated media attribute")
		}
		mediaTmpl := rest[:end]
		rest = rest[end:]
		ii := strings.Index(rest, "initialization=\"")
		if ii < 0 {
			t.Fatal("missing initialization attribute")
		}
		rest = rest[ii+len("initialization=\""):]
		end = strings.Index(rest, "\"")
		if end < 0 {
			t.Fatal("unterminated initialization attribute")
		}
		out = append(out, [2]string{mediaTmpl, rest[:end]})
		rest = rest[end:]
	}
	return out
}

func TestGoldenCrossCheck(t *testing.T) {
	for _, g := range goldenInputs() {
		// vp9_opus.mkv has no dash.json counterpart (reference goldens only
		// cover .mp4 inputs); it is covered by byte-equality alone.
		fixture := strings.TrimSuffix(g.file, ".mpd")
		jsonPath := filepath.Join("..", "..", "tests", "goldens", "reference", fixture, "dash.json")
		raw, err := os.ReadFile(jsonPath)
		if err != nil {
			t.Logf("skipping cross-check for %s: %v", g.file, err)
			continue
		}
		t.Run(g.file, func(t *testing.T) {
			var dj dashJSON
			if err := json.Unmarshal(raw, &dj); err != nil {
				t.Fatal(err)
			}
			got, err := BuildMPD(DefaultConfig(), testSegConf(), "{BASE}/", g.input)
			if err != nil {
				t.Fatal(err)
			}
			tmpls := extractTemplates(t, got)
			if len(tmpls) != len(dj.Representations) {
				t.Fatalf("got %d templates, dash.json has %d representations",
					len(tmpls), len(dj.Representations))
			}
			for i, rep := range dj.Representations {
				mediaTmpl, initTmpl := tmpls[i][0], tmpls[i][1]
				// startNumber is 1 in every recorded manifest
				if init := ExpandSegmentTemplate(initTmpl, 1, rep.ID); init != "{BASE}/"+rep.InitURL {
					t.Errorf("rep %s init: expanded %q, dash.json %q",
						rep.ID, init, rep.InitURL)
				}
				if len(rep.Segments) != rep.SegmentCount {
					t.Errorf("rep %s: %d segments listed, count says %d",
						rep.ID, len(rep.Segments), rep.SegmentCount)
				}
				for n, s := range rep.Segments {
					expanded := ExpandSegmentTemplate(mediaTmpl, uint32(n+1), rep.ID)
					if expanded != "{BASE}/"+s.URL {
						t.Errorf("rep %s seg %d: expanded %q, dash.json %q",
							rep.ID, n+1, expanded, s.URL)
					}
				}
			}
		})
	}
}
