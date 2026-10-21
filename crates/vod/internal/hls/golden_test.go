// Byte-equality gate: render index + master playlists from demuxed inputs
// and assert exact bytes against text recorded from the live reference.
//
// Recording (run once, stored under testdata/reference):
//
//	curl -s "http://127.0.0.1:8001/local/<loc>/content/<file>/<name>.m3u8" \
//	  -o testdata/reference/<loc>/<file>-<name>.m3u8
//
// Normalisation: NONE. The renderer takes the absolute base URL
// ("http://127.0.0.1:8001/local/<loc>/content/<file>/") as an input, so the
// absolute form the reference emits (absolute_index_urls /
// absolute_master_urls default on) is compared byte for byte, zero edits.
// The relative form (empty base) is covered separately in grammar_test.go.
//
// Renderer inputs and their provenance:
//   - tracks (bitrate, timescale, resolution, channels): the Go MP4 demuxer
//     (internal/mp4.ParseFile, read-only use) over the pinned corpus file.
//   - codec names: internal/codec.CodecName over the demuxed extra data.
//   - min_frame_duration: min over the parsed frame durations (the C caps
//     the walk at the first 20 stts entries, mp4_parser.c:50,637 — same
//     minimum for every fixture here, verified by FRAME-RATE equality).
//   - key_frame_bitrate: the C formula
//     (mp4_parser_parse_stsz_atom_key_frame_bitrate, mp4_parser.c:1640)
//     evaluated over the frame table (uniform sizes collapse to the same
//     value, so one formula covers both branches).
//   - segment durations: internal/segment.EstimateForSet over the max
//     selected-track DurationMillis (4000 ms, last_short — the reference
//     location config: vod_segment_duration 4000).
//   - container: SelectContainerForTracks under auto for /hls (gates the
//     first-track selection rule end to end), forced fMP4 for /hlsfmp4.
//
// Structural cross-check (gate 2): for the full-set v1-a1 cases the
// independently captured manifest goldens in
// tests/goldens/reference/<file>/<proto>.json must agree with the rendered
// text (segment count, declared durations, URI basenames, init URI).
package hls

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/codec"
	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/mp4"
	"github.com/kownip/vod/internal/segment"
)

// minFrameDuration derives media_info.min_frame_duration from a parsed frame
// table (see package note above).
func minFrameDuration(frames []media.Frame) uint32 {
	var min uint32
	for _, f := range frames {
		if f.Duration == 0 {
			continue
		}
		if min == 0 || f.Duration < min {
			min = f.Duration
		}
	}
	return min
}

// keyFrameBitrate evaluates mp4_parser_parse_stsz_atom_key_frame_bitrate
// (mp4_parser.c:1640-1720) over a parsed frame table.
func keyFrameBitrate(frames []media.Frame, timescale uint32, fullDuration uint64) uint32 {
	const maxTestSamples = 1000 // MAX_KEY_FRAME_BITRATE_TEST_SAMPLES (mp4_parser.c:53)
	var keys, sampled uint32
	var total uint64
	for _, f := range frames {
		if f.KeyFrame == 0 {
			continue
		}
		keys++
		if sampled < maxTestSamples {
			total += uint64(f.Size)
			sampled++
		}
	}
	if sampled == 0 || fullDuration == 0 {
		return 0
	}
	return uint32(total * uint64(keys) * uint64(timescale) * 8 / (uint64(sampled) * fullDuration))
}

type goldenCase struct {
	loc     string // hls | hlsfmp4
	fixture string
	spec    string // v1-a1 | a1 | v1  (subset of tracks to render)
	// noKeyFrameBitrate forces KeyFrameBitrate 0 (see below).
	noKeyFrameBitrate bool
	index             string // golden basename, "" to skip
	master            string
}

func goldenCases() []goldenCase {
	return []goldenCase{
		{"hls", "avc_aac.mp4", "v1-a1", false, "index-v1-a1", "master-v1-a1"},
		{"hlsfmp4", "avc_aac.mp4", "v1-a1", false, "index-v1-a1", "master-v1-a1"},
		{"hls", "hevc_aac.mp4", "v1-a1", false, "index-v1-a1", "master-v1-a1"},
		{"hls", "avc_aac_vfr.mp4", "v1-a1", false, "index-v1-a1", "master-v1-a1"},
		{"hls", "tiny_3s.mp4", "v1-a1", false, "index-v1-a1", "master-v1-a1"},
		{"hls", "avc_ac3.mp4", "v1-a1", false, "index-v1-a1", "master-v1-a1"},
		// allkey has no stss atom, so the C leaves key_frame_bitrate 0
		// (the atom-gated parser never runs) and emits no I-frame
		// variant. A frame table cannot distinguish "all key" from "no
		// stss", so the serving path must thread the demuxer's
		// stss-presence flag; until it does, the override below pins the
		// observed reference behaviour (no EXT-X-I-FRAME-STREAM-INF).
		{"hls", "avc_aac_allkey.mp4", "v1-a1", true, "index-v1-a1", "master-v1-a1"},
		{"hls", "avc_aac_2audio.mp4", "v1-a1", false, "", "master-v1-a1"},
		{"hls", "avc_aac.mp4", "a1", false, "index-a1", "master-a1"},
		{"hls", "avc_aac.mp4", "v1", false, "index-v1", "master-v1"},
	}
}

// keepSpec reports whether track (original per-type index) belongs to spec.
func keepSpec(spec string, mt media.MediaType, index uint32) bool {
	tok := map[media.MediaType]string{media.MediaTypeVideo: "v", media.MediaTypeAudio: "a"}[mt] +
		strconv.FormatUint(uint64(index+1), 10)
	for _, part := range strings.Split(spec, "-") {
		if part == tok {
			return true
		}
	}
	return false
}

func renderGolden(t *testing.T, c goldenCase) (index, master []byte) {
	t.Helper()
	data, err := os.ReadFile(filepath.Join("..", "..", "tests", "corpus", "files", c.fixture))
	if err != nil {
		t.Skipf("corpus file %s not present: %v", c.fixture, err)
	}
	ta, err := mp4.ParseFile(data, mp4.ParseOptions{})
	if err != nil {
		t.Fatalf("ParseFile %s: %v", c.fixture, err)
	}
	var tracks []*Track
	var maxMs uint64
	for i := range ta.Tracks {
		mt := &ta.Tracks[i].MediaInfo
		if !keepSpec(c.spec, mt.MediaType, ta.Tracks[i].Index) {
			continue
		}
		if uint64(mt.DurationMillis) > maxMs {
			maxMs = uint64(mt.DurationMillis)
		}
		tr := TrackFromMediaInfo(mt, ta.Tracks[i].Index, codec.CodecName(mt, nil), false)
		tr.MinFrameDuration = minFrameDuration(ta.Tracks[i].Frames)
		if !c.noKeyFrameBitrate {
			tr.KeyFrameBitrate = keyFrameBitrate(ta.Tracks[i].Frames, mt.Timescale, mt.FullDuration)
		}
		tracks = append(tracks, &tr)
	}
	if len(tracks) == 0 {
		t.Fatalf("%s %s: spec selected no tracks", c.fixture, c.spec)
	}

	sconf := &segment.Conf{SegmentDuration: 4000}
	if err := segment.InitConfig(sconf); err != nil {
		t.Fatal(err)
	}
	dur, err := segment.EstimateForSet(sconf,
		media.ClipTiming{SegmentBaseTime: media.SegmentBaseTimeRelative},
		false, 0, segment.SequenceInfo{}, maxMs)
	if err != nil {
		t.Fatal(err)
	}

	base := "http://127.0.0.1:8001/local/" + c.loc + "/content/" + c.fixture + "/"
	container := ContainerFMP4
	if c.loc == "hls" {
		container = SelectContainerForTracks(ContainerAuto, tracks, EncNone)
	}
	cfg := DefaultConfig()
	if c.index != "" {
		index, err = BuildIndexPlaylist(&IndexParams{
			Conf: cfg, BaseURL: base, SegmentsBaseURL: base, Container: container,
			Set:       PlaylistSet{Tracks: tracks, MediaTypeVOD: true, PresentationEnd: true},
			Durations: dur, MaxSegmentDuration: sconf.MaxSegmentDuration,
		})
		if err != nil {
			t.Fatal(err)
		}
	}
	if c.master != "" {
		master, err = BuildMasterPlaylist(&MasterParams{
			Conf: cfg, BaseURL: base, Tracks: tracks, Container: container,
			MediaTypeVOD: true, ClipCount: 1,
		})
		if err != nil {
			t.Fatal(err)
		}
	}
	return index, master
}

func TestReferenceGoldens(t *testing.T) {
	for _, c := range goldenCases() {
		name := c.loc + "/" + c.fixture + "/" + c.spec
		t.Run(name, func(t *testing.T) {
			index, master := renderGolden(t, c)
			if c.index != "" {
				want, err := os.ReadFile(filepath.Join("testdata", "reference", c.loc, c.fixture+"-"+c.index+".m3u8"))
				if err != nil {
					t.Fatal(err)
				}
				if string(index) != string(want) {
					t.Errorf("index mismatch:\n got:\n%s\nwant:\n%s", index, want)
				}
			}
			if c.master != "" {
				want, err := os.ReadFile(filepath.Join("testdata", "reference", c.loc, c.fixture+"-"+c.master+".m3u8"))
				if err != nil {
					t.Fatal(err)
				}
				if string(master) != string(want) {
					t.Errorf("master mismatch:\n got:\n%s\nwant:\n%s", master, want)
				}
			}
		})
	}
}

// structuralGolden mirrors the schema of
// tests/goldens/reference/<file>/<proto>.json for the fields compared here.
type structuralGolden struct {
	Representations []struct {
		Kind     string  `json:"kind"`
		InitURL  *string `json:"init_url"`
		Segments []struct {
			URL              string  `json:"url"`
			DeclaredDuration float64 `json:"declared_duration"`
		} `json:"segments"`
	} `json:"representations"`
}

// TestStructuralGoldens cross-checks the rendered text against the
// independently captured manifest goldens: segment count, per-segment
// declared duration and URI shapes must agree between the two artefacts.
func TestStructuralGoldens(t *testing.T) {
	for _, c := range goldenCases() {
		if c.index == "" || c.spec != "v1-a1" {
			continue // structural goldens cover full-set v1-a1 media playlists only
		}
		proto := c.loc
		if proto == "hls" {
			// hevc under /hls is fmp4-by-selection; the golden file's
			// protocol key for the TS location is still "hls".
		}
		name := c.loc + "/" + c.fixture
		t.Run(name, func(t *testing.T) {
			index, _ := renderGolden(t, c)
			raw, err := os.ReadFile(filepath.Join("..", "..", "tests", "goldens", "reference", c.fixture, proto+".json"))
			if err != nil {
				t.Skipf("no structural golden: %v", err)
			}
			var sg structuralGolden
			if err := json.Unmarshal(raw, &sg); err != nil {
				t.Fatal(err)
			}
			if len(sg.Representations) != 1 {
				t.Fatalf("want 1 representation, got %d", len(sg.Representations))
			}
			rep := sg.Representations[0]
			extinfs, uris, mapURI := parseIndex(string(index))
			if len(extinfs) != len(rep.Segments) {
				t.Fatalf("segment count: rendered %d, golden %d", len(extinfs), len(rep.Segments))
			}
			for i, s := range rep.Segments {
				if extinfs[i] != s.DeclaredDuration {
					t.Errorf("seg %d duration: rendered %v, golden %v", i+1, extinfs[i], s.DeclaredDuration)
				}
				if base(uris[i]) != s.URL {
					t.Errorf("seg %d url: rendered %q, golden %q", i+1, uris[i], s.URL)
				}
			}
			if rep.InitURL != nil {
				if mapURI == "" {
					t.Errorf("golden has init %q but rendered no MAP", *rep.InitURL)
				} else if base(mapURI) != *rep.InitURL {
					t.Errorf("init url: rendered %q, golden %q", mapURI, *rep.InitURL)
				}
			} else if mapURI != "" {
				t.Errorf("rendered MAP %q but golden has no init", mapURI)
			}
		})
	}
}

func base(url string) string {
	if i := strings.LastIndex(url, "/"); i >= 0 {
		return url[i+1:]
	}
	return url
}

// parseIndex extracts EXTINF durations, segment URIs and the MAP URI.
func parseIndex(text string) (durations []float64, uris []string, mapURI string) {
	for _, line := range strings.Split(text, "\n") {
		switch {
		case strings.HasPrefix(line, "#EXTINF:"):
			v, err := strconv.ParseFloat(strings.TrimSuffix(strings.TrimPrefix(line, "#EXTINF:"), ","), 64)
			if err != nil {
				continue
			}
			durations = append(durations, v)
		case strings.HasPrefix(line, "#EXT-X-MAP:URI=\""):
			mapURI = strings.TrimSuffix(strings.TrimPrefix(line, "#EXT-X-MAP:URI=\""), "\"")
		case line != "" && !strings.HasPrefix(line, "#"):
			uris = append(uris, line)
		}
	}
	return durations, uris, mapURI
}
