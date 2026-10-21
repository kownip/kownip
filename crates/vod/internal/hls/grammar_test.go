// Local form of the verify_grammar.py HLS rules (tests/verifier/).
// verify_grammar.py takes a URL, and no HTTP server exists yet (T8), so the
// same properties are asserted here over rendered bytes — absolute and
// relative forms. The end-to-end grammar check runs once T8 serves HTTP.
package hls

import (
	"regexp"
	"strconv"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/segment"
)

var (
	// SEQ_SPEC/TRACKS_SPEC from verify_grammar.py, HLS side.
	hlsSegRe    = regexp.MustCompile(`^seg-(?P<num>[0-9]+)(?P<spec>(?:-s[A-Za-z0-9_.]+|-f[1-9][0-9]*)?(?:-v[0-9]+)*(?:-a[0-9]+)*)\.(?P<ext>ts|m4s|vtt)$`)
	hlsInitRe   = regexp.MustCompile(`^init(?P<spec>(?:-c[1-9][0-9]*)?(?:-s[A-Za-z0-9_.]+|-f[1-9][0-9]*)?(?:-v[0-9]+)*(?:-a[0-9]+)*)\.mp4$`)
	hlsPlRe     = regexp.MustCompile(`^(?P<prefix>master|index|iframes)(?P<spec>(?:-s[A-Za-z0-9_.]+|-f[1-9][0-9]*)?(?:-v[0-9]+)*(?:-a[0-9]+)*)?\.m3u8$`)
	frameRateRe = regexp.MustCompile(`FRAME-RATE=([0-9]+)\.([0-9]{3})`)
)

// checkIndexGrammar asserts the verify_grammar.py media-playlist rules.
func checkIndexGrammar(t *testing.T, text, scope string) {
	t.Helper()
	var mediaSeq int = -1
	var version int = -1
	var haveMap bool
	var extinfs []string
	var segNums []int
	for _, line := range strings.Split(text, "\n") {
		switch {
		case strings.HasPrefix(line, "#EXT-X-MEDIA-SEQUENCE:"):
			mediaSeq, _ = strconv.Atoi(strings.TrimPrefix(line, "#EXT-X-MEDIA-SEQUENCE:"))
		case strings.HasPrefix(line, "#EXT-X-VERSION:"):
			version, _ = strconv.Atoi(strings.TrimPrefix(line, "#EXT-X-VERSION:"))
		case strings.HasPrefix(line, "#EXT-X-MAP:URI=\""):
			haveMap = true
			uri := strings.TrimSuffix(strings.TrimPrefix(line, "#EXT-X-MAP:URI=\""), "\"")
			if !hlsInitRe.MatchString(base(uri)) {
				t.Errorf("%s: MAP uri %q breaks init grammar", scope, uri)
			}
		case strings.HasPrefix(line, "#EXTINF:"):
			extinfs = append(extinfs, line)
		case line != "" && !strings.HasPrefix(line, "#"):
			m := hlsSegRe.FindStringSubmatch(base(line))
			if m == nil {
				t.Errorf("%s: segment uri %q breaks segment grammar", scope, line)
				continue
			}
			n, _ := strconv.Atoi(m[1])
			if n < 1 {
				t.Errorf("%s: segment numbering must be 1-based, got %q", scope, line)
			}
			segNums = append(segNums, n)
			if m[3] == "m4s" && !haveMap {
				t.Errorf("%s: .m4s segment without EXT-X-MAP", scope)
			}
		}
	}
	// 1-based numbering: first seg index == MEDIA-SEQUENCE.
	if len(segNums) > 0 && segNums[0] != mediaSeq {
		t.Errorf("%s: first seg %d != MEDIA-SEQUENCE %d", scope, segNums[0], mediaSeq)
	}
	// EXT-X-VERSION is 6 whenever EXT-X-MAP is present.
	if haveMap && version != 6 {
		t.Errorf("%s: MAP present but VERSION=%d, want 6", scope, version)
	}
	// Forbidden tags (absent from the whole C codebase).
	for _, tag := range []string{"EXT-X-DISCONTINUITY-SEQUENCE", "PROGRAM-DATE-TIME", "INDEPENDENT-SEGMENTS"} {
		if strings.Contains(text, tag) {
			t.Errorf("%s: invented tag %s present", scope, tag)
		}
	}
}

// checkMasterGrammar asserts the master-side structural rules.
func checkMasterGrammar(t *testing.T, text, scope string) {
	t.Helper()
	for _, line := range strings.Split(text, "\n") {
		switch {
		case strings.HasPrefix(line, "#EXT-X-STREAM-INF:"):
			for _, want := range []string{"PROGRAM-ID=1", "BANDWIDTH=", "CODECS=\""} {
				if !strings.Contains(line, want) {
					t.Errorf("%s: STREAM-INF missing %s: %q", scope, want, line)
				}
			}
			if strings.Contains(line, "RESOLUTION=") && !regexp.MustCompile(`RESOLUTION=[0-9]+x[0-9]+`).MatchString(line) {
				t.Errorf("%s: bad RESOLUTION: %q", scope, line)
			}
			if m := frameRateRe.FindStringSubmatch(line); strings.Contains(line, "FRAME-RATE=") && m == nil {
				t.Errorf("%s: bad FRAME-RATE: %q", scope, line)
			}
		case strings.HasPrefix(line, "#EXT-X-I-FRAME-STREAM-INF:"):
			m := regexp.MustCompile(`URI="([^"]+)"`).FindStringSubmatch(line)
			if m == nil || !hlsPlRe.MatchString(base(m[1])) || !strings.HasPrefix(base(m[1]), "iframes-") {
				t.Errorf("%s: bad iframe URI: %q", scope, line)
			}
		case line != "" && !strings.HasPrefix(line, "#"):
			if !hlsPlRe.MatchString(base(line)) {
				t.Errorf("%s: variant uri %q breaks playlist grammar", scope, line)
			}
		}
	}
}

func TestLocalGrammar(t *testing.T) {
	mkv := func() *segment.SegmentDurations {
		return &segment.SegmentDurations{
			Items: []segment.SegmentDurationItem{
				{SegmentIndex: 0, RepeatCount: 3, Duration: 4000},
				{SegmentIndex: 3, RepeatCount: 1, Duration: 21},
			},
			SegmentCount: 4, Timescale: 1000, Duration: 12021,
		}
	}
	v, a := vTrack(0), aTrack(0)
	v.FileURI, a.FileURI = "", ""
	for _, base := range []string{"", "http://127.0.0.1:8001/local/hls/content/avc_aac.mp4/"} {
		scope := "relative"
		if base != "" {
			scope = "absolute"
		}
		for _, container := range []ContainerFormat{ContainerMPEGTS, ContainerFMP4} {
			idx, err := BuildIndexPlaylist(&IndexParams{
				Conf: DefaultConfig(), BaseURL: base, SegmentsBaseURL: base, Container: container,
				Set:       PlaylistSet{Tracks: []*Track{v, a}, MediaTypeVOD: true, PresentationEnd: true},
				Durations: mkv(), MaxSegmentDuration: 4000,
			})
			if err != nil {
				t.Fatal(err)
			}
			checkIndexGrammar(t, string(idx), scope)
			mst, err := BuildMasterPlaylist(&MasterParams{
				Conf: DefaultConfig(), BaseURL: base, Tracks: []*Track{v, a},
				Container: container, MediaTypeVOD: true, ClipCount: 1,
			})
			if err != nil {
				t.Fatal(err)
			}
			checkMasterGrammar(t, string(mst), scope)
		}
	}
	// Discontinuity shape: -cN init tokens match the init grammar.
	disc, err := BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerFMP4,
		Set: PlaylistSet{Tracks: []*Track{vTrack(0), aTrack(0)}, MediaTypeVOD: true, PresentationEnd: true,
			UseDiscontinuity: true, HasInitialClip: true, InitialClipIndex: 2},
		Durations: &segment.SegmentDurations{
			Items: []segment.SegmentDurationItem{
				{SegmentIndex: 0, RepeatCount: 1, Duration: 4000},
				{SegmentIndex: 1, RepeatCount: 1, Duration: 4000, Discontinuity: true},
			},
			SegmentCount: 2, Timescale: 1000, Duration: 8000, Discontinuities: 1,
		},
		MaxSegmentDuration: 4000,
	})
	if err != nil {
		t.Fatal(err)
	}
	checkIndexGrammar(t, string(disc), "discontinuity")
	if !strings.Contains(string(disc), "init-c3-v1-a1.mp4") ||
		!strings.Contains(string(disc), "init-c4-v1-a1.mp4") {
		t.Errorf("clip-relative init URIs wrong:\n%s", disc)
	}
}
