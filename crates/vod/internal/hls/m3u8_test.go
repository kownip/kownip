// Unit tests for the HLS naming scheme, container selection and playlist
// builders. All expectations are hand-built from the C source cited in each
// case; the byte-equality gate against the live reference lives in
// golden_test.go.
package hls

import (
	"fmt"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/segment"
)

func vTrack(index uint32) *Track {
	return &Track{MediaType: media.MediaTypeVideo, Index: index, CodecID: media.CodecAVC,
		CodecName: "avc1.42c01e", Bitrate: 2001238, Width: 640, Height: 360,
		Timescale: 15360, MinFrameDuration: 512, KeyFrameBitrate: 154187}
}

func aTrack(index uint32) *Track {
	return &Track{MediaType: media.MediaTypeAudio, Index: index, CodecID: media.CodecAAC,
		CodecName: "mp4a.40.2", Bitrate: 128089, Timescale: 48000, Channels: 2}
}

func TestFormatDouble(t *testing.T) {
	for _, tc := range []struct {
		n, scale uint32
		want     string
	}{
		{4000, 1000, "4.000"}, // port of m3u8_builder_format_double, m3u8_builder.c:88
		{21, 1000, "0.021"},
		{3021, 1000, "3.021"},
		{0, 1000, "0.000"},
		{4, 1, "4"}, // scale == 1: integers only (m3u8_builder.c:97-100)
		{0, 1, "0"},
		{4500, 1000, "4.500"},
	} {
		if got := FormatDouble(tc.n, tc.scale); got != tc.want {
			t.Errorf("FormatDouble(%d, %d) = %q, want %q", tc.n, tc.scale, got, tc.want)
		}
	}
}

func TestAppendTracksSpec(t *testing.T) {
	v, a := vTrack(0), aTrack(0)
	sub := &Track{MediaType: media.MediaTypeSubtitle, Index: 0}
	for _, tc := range []struct {
		name     string
		tracks   []*Track
		multiSeq bool
		want     string
	}{
		{"muxed", []*Track{v, a}, false, "-v1-a1"},
		{"audio-only", []*Track{a}, false, "-a1"},
		{"video-only", []*Track{v}, false, "-v1"},
		// Subtitles emit nothing (manifest_utils.c:392: media_type <= AUDIO).
		{"subtitle-skipped", []*Track{v, a, sub}, false, "-v1-a1"},
		{"subtitle-only-empty", []*Track{sub}, false, ""},
		{"nil-skipped", []*Track{nil, a}, false, "-a1"},
		{"second-indexes", []*Track{vTrack(1), aTrack(2)}, false, "-v2-a3"},
	} {
		if got := TracksSpec(tc.tracks, tc.multiSeq); got != tc.want {
			t.Errorf("%s: got %q, want %q", tc.name, got, tc.want)
		}
	}

	// Multi-sequence: -f<seq+1> per sequence run (manifest_utils.c:374-390).
	v2 := vTrack(0)
	v2.SequenceIndex = 1
	if got := TracksSpec([]*Track{v, v2}, true); got != "-f1-v1-f2-v1" {
		t.Errorf("multiseq -f: got %q", got)
	}
	v3 := vTrack(0)
	v3.SequenceID = "abc"
	v3.SequenceIndex = 0
	if got := TracksSpec([]*Track{v3}, true); got != "-sabc-v1" {
		t.Errorf("multiseq -s: got %q", got)
	}
	// Over-long ids fall back to -f (manifest_utils.c:381).
	v4 := vTrack(0)
	v4.SequenceID = "0123456789abcdef"
	if got := TracksSpec([]*Track{v4}, true); got != "-f1-v1" {
		t.Errorf("multiseq long id: got %q", got)
	}
}

func TestAppendIndexURL(t *testing.T) {
	v, a := vTrack(0), aTrack(0)
	// Relative form.
	if got := string(AppendIndexURL(nil, "index", []*Track{v, a}, false, "", "")); got != "index-v1-a1.m3u8" {
		t.Errorf("relative: got %q", got)
	}
	// Absolute form with trailing slash: verbatim prepend.
	base := "http://h/local/hls/content/f.mp4/"
	if got := string(AppendIndexURL(nil, "index", []*Track{v, a}, false, base, "")); got != base+"index-v1-a1.m3u8" {
		t.Errorf("absolute: got %q", got)
	}
	// Absolute without trailing slash: splice the file URI
	// (m3u8_builder.c:799-817). The splice is verbatim: base + uri + "/".
	v.FileURI = "f.mp4"
	a.FileURI = "f.mp4"
	if got := string(AppendIndexURL(nil, "index", []*Track{v, a}, false, "http://h", "set-uri")); got != "http://hf.mp4/index-v1-a1.m3u8" {
		t.Errorf("file-uri branch: got %q", got)
	}
	// Tracks spanning files fall back to the set URI.
	a.FileURI = "other.mp4"
	if got := string(AppendIndexURL(nil, "index", []*Track{v, a}, false, "http://h", "set-uri")); got != "http://hset-uri/index-v1-a1.m3u8" {
		t.Errorf("set-uri branch: got %q", got)
	}
}

func TestSelectContainer(t *testing.T) {
	avc := vTrack(0)
	hevc := vTrack(0)
	hevc.CodecID = media.CodecHEVC
	vp9 := vTrack(0)
	vp9.CodecID = media.CodecVP9
	for _, tc := range []struct {
		name       string
		configured ContainerFormat
		track      *Track
		enc        EncryptionMethod
		want       ContainerFormat
	}{
		// ngx_http_vod_hls.c:78-97: first track video non-AVC -> fMP4.
		{"avc-ts", ContainerAuto, avc, EncNone, ContainerMPEGTS},
		{"hevc-fmp4", ContainerAuto, hevc, EncNone, ContainerFMP4},
		{"vp9-fmp4", ContainerAuto, vp9, EncNone, ContainerFMP4},
		// Audio-only first track -> MPEG-TS even with video elsewhere.
		{"audio-first-ts", ContainerAuto, aTrack(0), EncNone, ContainerMPEGTS},
		// Explicit config wins; SAMPLE-AES-CENC forces fMP4.
		{"forced-fmp4", ContainerFMP4, avc, EncNone, ContainerFMP4},
		{"forced-ts", ContainerMPEGTS, hevc, EncNone, ContainerMPEGTS},
		{"cenc-fmp4", ContainerAuto, avc, EncSampleAESCENC, ContainerFMP4},
	} {
		got := SelectContainerForTracks(tc.configured, []*Track{tc.track}, tc.enc)
		if got != tc.want {
			t.Errorf("%s: got %v, want %v", tc.name, got, tc.want)
		}
	}
	if got := SelectContainerForTracks(ContainerAuto, nil, EncNone); got != ContainerMPEGTS {
		t.Errorf("empty set: got %v", got)
	}
}

func indexDurations() *segment.SegmentDurations {
	return &segment.SegmentDurations{
		Items: []segment.SegmentDurationItem{
			{SegmentIndex: 0, RepeatCount: 3, Duration: 4000},
			{SegmentIndex: 3, RepeatCount: 1, Duration: 21},
		},
		SegmentCount: 4, Timescale: 1000, Duration: 12021,
	}
}

func TestBuildIndexTS(t *testing.T) {
	v, a := vTrack(0), aTrack(0)
	got, err := BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerMPEGTS,
		Set:       PlaylistSet{Tracks: []*Track{v, a}, MediaTypeVOD: true, PresentationEnd: true},
		Durations: indexDurations(), MaxSegmentDuration: 4000,
	})
	if err != nil {
		t.Fatal(err)
	}
	want := "#EXTM3U\n" +
		"#EXT-X-TARGETDURATION:4\n" +
		"#EXT-X-ALLOW-CACHE:YES\n" +
		"#EXT-X-PLAYLIST-TYPE:VOD\n" +
		"#EXT-X-VERSION:3\n" +
		"#EXT-X-MEDIA-SEQUENCE:1\n" +
		"#EXTINF:4.000,\nseg-1-v1-a1.ts\n" +
		"#EXTINF:4.000,\nseg-2-v1-a1.ts\n" +
		"#EXTINF:4.000,\nseg-3-v1-a1.ts\n" +
		"#EXTINF:0.021,\nseg-4-v1-a1.ts\n" +
		"#EXT-X-ENDLIST\n"
	if string(got) != want {
		t.Errorf("mismatch:\n got:\n%s\nwant:\n%s", got, want)
	}
}

func TestIndexRunLengthExpansionCopiesExtinf(t *testing.T) {
	// The repeats must copy the first EXTINF bytes verbatim
	// (m3u8_builder.c:716-721): collect the EXTINF lines, all equal.
	v, a := vTrack(0), aTrack(0)
	got, err := BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerMPEGTS,
		Set: PlaylistSet{Tracks: []*Track{v, a}, MediaTypeVOD: true, PresentationEnd: true},
		Durations: &segment.SegmentDurations{
			Items:        []segment.SegmentDurationItem{{SegmentIndex: 0, RepeatCount: 3, Duration: 4000}},
			SegmentCount: 3, Timescale: 1000, Duration: 12000,
		},
		MaxSegmentDuration: 4000,
	})
	if err != nil {
		t.Fatal(err)
	}
	if n := strings.Count(string(got), "#EXTINF:4.000,\n"); n != 3 {
		t.Errorf("want 3 identical EXTINF lines, got %d:\n%s", n, got)
	}
}

func TestIndexTargetDurationFloor(t *testing.T) {
	// TARGETDURATION floors at ceil(max_segment_duration/1000)
	// (m3u8_builder.c:568-573): a 3.021 s asset with 4 s segments -> 4.
	v, a := vTrack(0), aTrack(0)
	got, err := BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerMPEGTS,
		Set: PlaylistSet{Tracks: []*Track{v, a}, MediaTypeVOD: true, PresentationEnd: true},
		Durations: &segment.SegmentDurations{
			Items:        []segment.SegmentDurationItem{{SegmentIndex: 0, RepeatCount: 1, Duration: 3021}},
			SegmentCount: 1, Timescale: 1000, Duration: 3021,
		},
		MaxSegmentDuration: 4000,
	})
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(got), "#EXT-X-TARGETDURATION:4\n") {
		t.Errorf("floor missing:\n%s", got)
	}
	// And a longer max wins over the conf floor.
	got, err = BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerMPEGTS,
		Set: PlaylistSet{Tracks: []*Track{v, a}, MediaTypeVOD: true, PresentationEnd: true},
		Durations: &segment.SegmentDurations{
			Items:        []segment.SegmentDurationItem{{SegmentIndex: 0, RepeatCount: 1, Duration: 4500}},
			SegmentCount: 1, Timescale: 1000, Duration: 4500,
		},
		MaxSegmentDuration: 4000,
	})
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(got), "#EXT-X-TARGETDURATION:5\n#EXT-X-ALLOW-CACHE:YES\n") {
		t.Errorf("round(max) missing:\n%s", got)
	}
}

func TestIndexFMP4VersionAndMap(t *testing.T) {
	v, a := vTrack(0), aTrack(0)
	got, err := BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerFMP4,
		BaseURL: "http://h/dir/", SegmentsBaseURL: "http://h/dir/",
		Set: PlaylistSet{Tracks: []*Track{v, a}, MediaTypeVOD: true, PresentationEnd: true},
		Durations: &segment.SegmentDurations{
			Items:        []segment.SegmentDurationItem{{SegmentIndex: 0, RepeatCount: 1, Duration: 4000}},
			SegmentCount: 1, Timescale: 1000, Duration: 4000,
		},
		MaxSegmentDuration: 4000,
	})
	if err != nil {
		t.Fatal(err)
	}
	s := string(got)
	for _, want := range []string{
		"#EXT-X-VERSION:6\n",
		"#EXT-X-MAP:URI=\"http://h/dir/init-v1-a1.mp4\"\n",
		"seg-1-v1-a1.m4s\n",
	} {
		if !strings.Contains(s, want) {
			t.Errorf("missing %q:\n%s", want, s)
		}
	}
}

func TestIndexDiscontinuityClipSpec(t *testing.T) {
	// Discontinuity mode with a valid initial clip: MAPs carry -c1, -c2
	// (m3u8_builder.c:671-700); the tag precedes each following run.
	v, a := vTrack(0), aTrack(0)
	got, err := BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerFMP4,
		Set: PlaylistSet{Tracks: []*Track{v, a}, MediaTypeVOD: true, PresentationEnd: true,
			UseDiscontinuity: true, HasInitialClip: true, InitialClipIndex: 0},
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
	s := string(got)
	for _, want := range []string{
		"#EXT-X-MAP:URI=\"init-c1-v1-a1.mp4\"\n",
		"#EXT-X-DISCONTINUITY\n#EXT-X-MAP:URI=\"init-c2-v1-a1.mp4\"\n",
	} {
		if !strings.Contains(s, want) {
			t.Errorf("missing %q:\n%s", want, s)
		}
	}
	// Zero-duration items emit no URI but keep a preceding discontinuity tag.
	got, err = BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerMPEGTS,
		Set: PlaylistSet{Tracks: []*Track{v, a}, MediaTypeVOD: true, PresentationEnd: true},
		Durations: &segment.SegmentDurations{
			Items: []segment.SegmentDurationItem{
				{SegmentIndex: 0, RepeatCount: 1, Duration: 4000},
				{SegmentIndex: 1, RepeatCount: 1, Duration: 0, Discontinuity: true},
			},
			SegmentCount: 2, Timescale: 1000, Duration: 4000, Discontinuities: 1,
		},
		MaxSegmentDuration: 4000,
	})
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(got), "seg-2-") {
		t.Errorf("zero-duration segment must emit no URI:\n%s", got)
	}
}

func TestIndexVariants(t *testing.T) {
	v, a := vTrack(0), aTrack(0)
	// Media sequence follows items[0] (m3u8_builder.c:660-664).
	got, err := BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerMPEGTS,
		Set: PlaylistSet{Tracks: []*Track{v, a}, MediaTypeVOD: true, PresentationEnd: true},
		Durations: &segment.SegmentDurations{
			Items:        []segment.SegmentDurationItem{{SegmentIndex: 4, RepeatCount: 1, Duration: 4000}},
			SegmentCount: 5, Timescale: 1000, Duration: 20000,
		},
		MaxSegmentDuration: 4000,
	})
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(got), "#EXT-X-MEDIA-SEQUENCE:5\n") ||
		!strings.Contains(string(got), "seg-5-v1-a1.ts\n") {
		t.Errorf("sequence offset wrong:\n%s", got)
	}
	// No ENDLIST without presentation end; no PLAYLIST-TYPE for sliding live.
	got, err = BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerMPEGTS,
		Set:       PlaylistSet{Tracks: []*Track{v, a}},
		Durations: indexDurations(), MaxSegmentDuration: 4000,
	})
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(got), "ENDLIST") || strings.Contains(string(got), "PLAYLIST-TYPE") {
		t.Errorf("live sliding window must omit both:\n%s", got)
	}
	// EVENT type.
	got, err = BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerMPEGTS,
		Set:       PlaylistSet{Tracks: []*Track{v, a}, IsLiveEvent: true},
		Durations: indexDurations(), MaxSegmentDuration: 4000,
	})
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(got), "#EXT-X-PLAYLIST-TYPE:EVENT\n") {
		t.Errorf("EVENT missing:\n%s", got)
	}
	// Subtitle-only: .vtt suffix, conf version, no MAP.
	sub := &Track{MediaType: media.MediaTypeSubtitle, Index: 0}
	got, err = BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerFMP4,
		Set:       PlaylistSet{Tracks: []*Track{sub}, MediaTypeVOD: true, PresentationEnd: true},
		Durations: indexDurations(), MaxSegmentDuration: 4000,
	})
	if err != nil {
		t.Fatal(err)
	}
	s := string(got)
	if !strings.Contains(s, "seg-1.vtt\n") || strings.Contains(s, "EXT-X-MAP") ||
		!strings.Contains(s, "#EXT-X-VERSION:3\n") {
		t.Errorf("subtitle-only shape wrong:\n%s", s)
	}
	// Errors: empty durations, encryption, and (master) no tracks.
	if _, err := BuildIndexPlaylist(&IndexParams{Conf: DefaultConfig()}); err == nil {
		t.Error("empty durations must fail")
	}
	if _, err := BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerMPEGTS,
		Set: PlaylistSet{Tracks: []*Track{v}}, Durations: indexDurations(),
		Encryption: EncAES128,
	}); err == nil {
		t.Error("encryption must fail closed")
	}
	if _, err := BuildMasterPlaylist(&MasterParams{Conf: DefaultConfig()}); err == nil {
		t.Error("master without tracks must fail")
	}
}

func TestMasterMuxed(t *testing.T) {
	v, a := vTrack(0), aTrack(0)
	got, err := BuildMasterPlaylist(&MasterParams{
		Conf: DefaultConfig(), BaseURL: "http://h/dir/", Tracks: []*Track{v, a},
		Container: ContainerMPEGTS, MediaTypeVOD: true, ClipCount: 1,
	})
	if err != nil {
		t.Fatal(err)
	}
	want := "#EXTM3U\n" +
		"#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=2129327,RESOLUTION=640x360,FRAME-RATE=30.000,CODECS=\"avc1.42c01e,mp4a.40.2\"\n" +
		"http://h/dir/index-v1-a1.m3u8\n\n" +
		"#EXT-X-I-FRAME-STREAM-INF:BANDWIDTH=154187,RESOLUTION=640x360,CODECS=\"avc1.42c01e\",URI=\"http://h/dir/iframes-v1-a1.m3u8\"\n"
	if string(got) != want {
		t.Errorf("mismatch:\n got:\n%s\nwant:\n%s", got, want)
	}
}

func TestMasterShapes(t *testing.T) {
	v, a := vTrack(0), aTrack(0)
	// Audio-only: no resolution/frame-rate, no iframe variant.
	got, err := BuildMasterPlaylist(&MasterParams{
		Conf: DefaultConfig(), Tracks: []*Track{a}, MediaTypeVOD: true, ClipCount: 1,
	})
	if err != nil {
		t.Fatal(err)
	}
	want := "#EXTM3U\n#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=128089,CODECS=\"mp4a.40.2\"\nindex-a1.m3u8\n\n"
	if string(got) != want {
		t.Errorf("audio-only:\n got:\n%s\nwant:\n%s", got, want)
	}
	// AVERAGE-BANDWIDTH appears only when nonzero (m3u8_builder.c:1174).
	v2 := vTrack(0)
	v2.AvgBitrate = 1900000
	a2 := aTrack(0)
	a2.AvgBitrate = 120000
	got, err = BuildMasterPlaylist(&MasterParams{
		Conf: DefaultConfig(), Tracks: []*Track{v2, a2}, Container: ContainerFMP4,
		MediaTypeVOD: true, ClipCount: 1,
	})
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(got), ",AVERAGE-BANDWIDTH=2020000\n") {
		t.Errorf("avg bandwidth:\n%s", got)
	}
	// VIDEO-RANGE variants (m3u8_builder.c:1056-1078).
	for _, tc := range []struct {
		chr, dovi string
		want      string
	}{
		{"1", "", ",VIDEO-RANGE=SDR"},
		{"16", "", ",VIDEO-RANGE=PQ"},
		{"18", "", ",VIDEO-RANGE=HLG"}, // deliberate: reference says PQ
		{"0", "dovi", ",VIDEO-RANGE=PQ"},
		{"0", "", ""},
	} {
		vv := vTrack(0)
		fmt.Sscanf(tc.chr, "%d", &vv.TransferChr)
		vv.IsDovi = tc.dovi != ""
		g, err := BuildMasterPlaylist(&MasterParams{
			Conf: DefaultConfig(), Tracks: []*Track{vv}, Container: ContainerFMP4,
			MediaTypeVOD: true, ClipCount: 1,
		})
		if err != nil {
			t.Fatal(err)
		}
		if tc.want == "" {
			if strings.Contains(string(g), "VIDEO-RANGE") {
				t.Errorf("chr %s: unexpected VIDEO-RANGE:\n%s", tc.chr, g)
			}
		} else if !strings.Contains(string(g), tc.want) {
			t.Errorf("chr %s: missing %s:\n%s", tc.chr, tc.want, g)
		}
	}
	// CLOSED-CAPTIONS: absent entirely when the set has none (NULL), NONE
	// when the set carries an empty group (m3u8_builder.c:1192-1199).
	g, _ := BuildMasterPlaylist(&MasterParams{
		Conf: DefaultConfig(), Tracks: []*Track{v, a}, Container: ContainerFMP4,
		MediaTypeVOD: true, ClipCount: 1,
	})
	if strings.Contains(string(g), "CLOSED-CAPTIONS") {
		t.Errorf("NULL cc must emit no tag:\n%s", g)
	}
	g, _ = BuildMasterPlaylist(&MasterParams{
		Conf: DefaultConfig(), Tracks: []*Track{v, a}, Container: ContainerFMP4,
		MediaTypeVOD: true, ClipCount: 1, ClosedCaptionsSet: true,
	})
	if !strings.Contains(string(g), ",CLOSED-CAPTIONS=NONE\n") {
		t.Errorf("empty cc must emit NONE:\n%s", g)
	}
	g, _ = BuildMasterPlaylist(&MasterParams{
		Conf: DefaultConfig(), Tracks: []*Track{v, a}, Container: ContainerFMP4,
		MediaTypeVOD: true, ClipCount: 1, ClosedCaptionsSet: true,
		ClosedCaptions: []ClosedCaption{{ID: "CC1", Label: "English", Language: "en"}},
	})
	s := string(g)
	if !strings.Contains(s, "#EXT-X-MEDIA:TYPE=CLOSED-CAPTIONS,GROUP-ID=\"cc0\",NAME=\"English\",LANGUAGE=\"en\",AUTOSELECT=YES,DEFAULT=YES,INSTREAM-ID=\"CC1\"\n") ||
		!strings.Contains(s, ",CLOSED-CAPTIONS=\"cc0\"\n") {
		t.Errorf("cc group:\n%s", s)
	}
	// Subtitle rendition group + SUBTITLES tag. A side-file track (no
	// EmbeddedSubtitle) keeps the bare "index.m3u8" URI: the tracks spec
	// emits nothing for it (manifest_utils.c:392). Subtitles are off by
	// default unless the container says otherwise, so there is no
	// first-group fallback (task B1b; the embedded/token forms are covered
	// in subtitle_master_test.go).
	sub := &Track{MediaType: media.MediaTypeSubtitle, Index: 0, Label: "English", LangStr: "en"}
	g, _ = BuildMasterPlaylist(&MasterParams{
		Conf: DefaultConfig(), Tracks: []*Track{v, a, sub}, Container: ContainerFMP4,
		MediaTypeVOD: true, ClipCount: 1,
	})
	s = string(g)
	if !strings.Contains(s, "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"English\",LANGUAGE=\"en\",AUTOSELECT=NO,DEFAULT=NO,URI=\"index.m3u8\"") {
		t.Errorf("subtitle rendition:\n%s", s)
	}
	if !strings.Contains(s, ",SUBTITLES=\"subs\"") {
		t.Errorf("subtitle tag:\n%s", s)
	}
}

func TestMasterAlternativeAudio(t *testing.T) {
	// Two audio codecs -> distinct groups -> EXT-X-MEDIA + AUDIO tag on the
	// variant (m3u8_builder.c:1184-1187, 1452-1462). Deviation from the
	// reference: the variant is video-only (unmuxed fallback in
	// BuildMasterPlaylist). A muxed variant alongside an AUDIO group makes
	// hls.js create separate audio/video SourceBuffers and then fail to
	// append the muxed init as an "audiovideo" track (fatal
	// bufferAppendError, HlsJsTrackRemovedError).
	v := vTrack(0)
	a1 := aTrack(0)
	a2 := &Track{MediaType: media.MediaTypeAudio, Index: 1, CodecID: media.CodecAC3,
		CodecName: "ac-3", Bitrate: 192000, Timescale: 48000, Channels: 6}
	got, err := BuildMasterPlaylist(&MasterParams{
		Conf: DefaultConfig(), Tracks: []*Track{v, a1, a2}, Container: ContainerFMP4,
		MediaTypeVOD: true, ClipCount: 1,
	})
	if err != nil {
		t.Fatal(err)
	}
	want := "#EXTM3U\n" +
		"\n" +
		"#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio0\",NAME=\"default\",AUTOSELECT=YES,DEFAULT=YES,CHANNELS=\"2\",URI=\"index-a1.m3u8\"\n" +
		"#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio1\",NAME=\"default\",AUTOSELECT=NO,DEFAULT=NO,CHANNELS=\"6\",URI=\"index-a2.m3u8\"\n" +
		"\n" +
		"#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=2129327,RESOLUTION=640x360,FRAME-RATE=30.000,CODECS=\"avc1.42c01e,mp4a.40.2\",AUDIO=\"audio0\"\n" +
		"index-v1.m3u8\n" +
		"\n" +
		"#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=2193238,RESOLUTION=640x360,FRAME-RATE=30.000,CODECS=\"avc1.42c01e,ac-3\",AUDIO=\"audio1\"\n" +
		"index-v1.m3u8\n" +
		"\n"
	if string(got) != want {
		t.Errorf("mismatch:\n got:\n%s\nwant:\n%s", got, want)
	}

	// Same-codec tracks with differing labels (multi-audio by label, e.g.
	// two FLAC tracks): one video-only variant plus one AUDIO group, with
	// one rendition URI per track.
	f1 := aTrack(0)
	f1.CodecID = media.CodecFLAC
	f1.CodecName = "fLaC"
	f1.Label = "FLAC 2.0"
	f1.LangStr = "ja"
	f2 := aTrack(1)
	f2.CodecID = media.CodecFLAC
	f2.CodecName = "fLaC"
	f2.Label = "Commentary"
	f2.LangStr = "ja"
	got, err = BuildMasterPlaylist(&MasterParams{
		Conf: DefaultConfig(), Tracks: []*Track{v, f1, f2}, Container: ContainerFMP4,
		MediaTypeVOD: true, ClipCount: 1,
	})
	if err != nil {
		t.Fatal(err)
	}
	s := string(got)
	for _, want := range []string{
		"#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio8\",NAME=\"FLAC 2.0\",LANGUAGE=\"ja\",AUTOSELECT=YES,DEFAULT=YES,CHANNELS=\"2\",URI=\"index-a1.m3u8\"\n",
		"#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio8\",NAME=\"Commentary\",LANGUAGE=\"ja\",AUTOSELECT=NO,DEFAULT=NO,CHANNELS=\"2\",URI=\"index-a2.m3u8\"\n",
		"CODECS=\"avc1.42c01e,fLaC\",AUDIO=\"audio8\"\n",
		"index-v1.m3u8\n",
	} {
		if !strings.Contains(s, want) {
			t.Errorf("missing %q:\n%s", want, s)
		}
	}
	if n := strings.Count(s, "#EXT-X-STREAM-INF"); n != 1 {
		t.Errorf("want 1 video-only variant, got %d:\n%s", n, s)
	}
	if strings.Contains(s, "index-v1-a1.m3u8") {
		t.Errorf("variant must be video-only, not muxed:\n%s", s)
	}
}

func TestRequestDescriptors(t *testing.T) {
	// Spot values from the hls_*_request table (ngx_http_vod_hls.c:1006-1104).
	if IndexRequest.Class != httpx.ClassManifest || IndexRequest.Timescale != 90000 {
		t.Errorf("index desc: %+v", IndexRequest)
	}
	if MasterRequest.Class != httpx.ClassOther || MasterRequest.Flags != 0 {
		t.Errorf("master desc: %+v", MasterRequest)
	}
	if TSSegmentRequest.Class != httpx.ClassSegment {
		t.Errorf("ts desc: %+v", TSSegmentRequest)
	}
	if VTTSegmentRequest.Timescale != WebVTTTimescale {
		t.Errorf("vtt desc: %+v", VTTSegmentRequest)
	}
	if FMP4InitRequest.ParseType&(media.ParseFlagSaveRawAtoms) == 0 {
		t.Errorf("init desc: %+v", FMP4InitRequest)
	}
	if got := FragmentContentType(1); got != ContentTypeMP4Video {
		t.Errorf("video content type: %q", got)
	}
	if got := FragmentContentType(0); got != ContentTypeMP4Audio {
		t.Errorf("audio content type: %q", got)
	}
}
