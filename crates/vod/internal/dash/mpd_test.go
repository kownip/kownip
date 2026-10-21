package dash

import (
	"strings"
	"testing"
	"time"

	"github.com/kownip/vod/internal/codec"
	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/segment"
)

func unixMillis(ms int64) time.Time { return time.Unix(ms/1000, 0).UTC() }

// testSegConf returns the reference test-config segmenter: 4 s segments,
// last_short, estimate, max — the settings behind every recorded golden
// (tests/reference/nginx.conf: vod_segment_duration 4000, all other
// segmenter knobs at their defaults).
func testSegConf() *segment.Conf {
	c := &segment.Conf{
		SegmentDuration:        4000,
		CountPolicy:            segment.CountLastShort,
		DurationsMode:          segment.DurationsEstimate,
		ManifestDurationPolicy: segment.DurationMax,
		GopLookBehind:          10000,
		GopLookAhead:           1000,
	}
	if err := segment.InitConfig(c); err != nil {
		panic(err)
	}
	return c
}

func videoTrack(codecID media.CodecID, name string, bitrate uint32, durMillis uint32, minFrame uint32, w, h uint16, index uint32) Track {
	return Track{
		Info: media.MediaInfo{
			MediaType:        media.MediaTypeVideo,
			Timescale:        media.DASHTimescale,
			DurationMillis:   durMillis,
			Bitrate:          bitrate,
			MinFrameDuration: minFrame,
			CodecID:          codecID,
			CodecName:        name,
			Video:            &media.VideoInfo{Width: w, Height: h},
		},
		Index: index,
	}
}

func audioTrack(codecID media.CodecID, name string, bitrate uint32, durMillis uint32, sampleRate uint32, index uint32) Track {
	return Track{
		Info: media.MediaInfo{
			MediaType:      media.MediaTypeAudio,
			Timescale:      media.DASHTimescale,
			DurationMillis: durMillis,
			Bitrate:        bitrate,
			CodecID:        codecID,
			CodecName:      name,
			Audio:          &media.AudioInfo{SampleRate: sampleRate},
		},
		Index: index,
	}
}

func singleClipInput(tracks []Track, totalMillis uint64) Input {
	return Input{
		Type: media.MediaSetVOD,
		Timing: media.ClipTiming{
			TotalDuration:   totalMillis,
			SegmentBaseTime: media.SegmentBaseTimeRelative,
		},
		InitialClipIndex: InvalidClipIndex,
		Clips:            [][]Track{tracks},
	}
}

func TestFrameRate(t *testing.T) {
	// expected values follow dash_packager_write_frame_rate
	// (dash_packager.c:652-672): GCD-reduce against 90000.
	cases := []struct {
		duration uint32
		want     string
	}{
		{3000, "30"},      // avc_aac.mp4 video (512 @15360 rescaled to 90k)
		{2970, "1000/33"}, // vp9_opus.mkv video (33ms @1k rescaled to 90k)
		{1500, "60"},      // 60fps
		{3600, "25"},      // 25fps
		{1800, "50"},      // 50fps
		{90000, "1"},      // 1fps
		{1001, "90000/1001"},
		{0, "0"}, // unreachable in the C (its subtraction gcd would hang);
		// demuxers guarantee nonzero and update_timescale clamps to >= 1
		// (ngx_http_vod_module.c:2814-2820)
	}
	for _, tc := range cases {
		if got := frameRate(tc.duration); got != tc.want {
			t.Errorf("frameRate(%d) = %q, want %q", tc.duration, got, tc.want)
		}
	}
}

func TestTrackSpec(t *testing.T) {
	// port of dash_packager_get_track_spec (dash_packager.c:354-383)
	if got := trackSpec(false, 0, 0, media.MediaTypeVideo); got != "v1-x3" {
		t.Errorf("video spec = %q", got)
	}
	if got := trackSpec(false, 0, 1, media.MediaTypeAudio); got != "a2-x3" {
		t.Errorf("audio spec = %q", got)
	}
	if got := trackSpec(true, 2, 0, media.MediaTypeVideo); got != "f3-v1-x3" {
		t.Errorf("multi-seq spec = %q", got)
	}
	if got := trackSpec(true, InvalidSequenceIndex, 0, media.MediaTypeVideo); got != "v1-x3" {
		t.Errorf("invalid seq spec = %q", got)
	}
	// the C switch has no subtitle case: empty spec
	if got := trackSpec(false, 0, 0, media.MediaTypeSubtitle); got != "" {
		t.Errorf("subtitle spec = %q", got)
	}
}

func TestClipSpec(t *testing.T) {
	// port of dash_packager_get_clip_spec (dash_packager.c:337-352)
	if got := clipSpec(true, 0, 1); got != "c2-" {
		t.Errorf("clip spec = %q", got)
	}
	if got := clipSpec(false, 0, 1); got != "" {
		t.Errorf("non-disc clip spec = %q", got)
	}
	if got := clipSpec(true, InvalidClipIndex, 0); got != "" {
		t.Errorf("invalid initial clip spec = %q", got)
	}
}

func TestCompareTracks(t *testing.T) {
	mk := func(mt media.MediaType, bitrate uint32, name, label string, w, h uint16) *media.MediaInfo {
		mi := &media.MediaInfo{MediaType: mt, Bitrate: bitrate, CodecName: name}
		mi.Tags.Label = label
		if mt == media.MediaTypeVideo {
			mi.Video = &media.VideoInfo{Width: w, Height: h}
		}
		return mi
	}
	// duplicate iff |diff| < threshold: the C bails (not a duplicate)
	// when a+threshold <= b (dash_packager.c:311-312), so a difference of
	// exactly 4096 does NOT count. The brief's English ("differs by <=") is
	// off by one at the boundary; the code rules.
	a := mk(media.MediaTypeVideo, 1000000, "avc1.64001f", "", 640, 360)
	if !compareTracks(4096, a, mk(media.MediaTypeVideo, 1004095, "avc1.64001f", "", 640, 360)) {
		t.Error("diff == threshold-1 should be duplicate")
	}
	if compareTracks(4096, a, mk(media.MediaTypeVideo, 1004096, "avc1.64001f", "", 640, 360)) {
		t.Error("diff == threshold should not be duplicate")
	}
	if compareTracks(4096, a, mk(media.MediaTypeVideo, 1000000, "hvc1.1.6.L93.B0", "", 640, 360)) {
		t.Error("codec mismatch should not be duplicate")
	}
	if compareTracks(4096, a, mk(media.MediaTypeVideo, 1000000, "avc1.64001f", "", 1280, 720)) {
		t.Error("resolution mismatch should not be duplicate")
	}
	zero := mk(media.MediaTypeVideo, 0, "avc1.64001f", "", 640, 360)
	if compareTracks(4096, zero, mk(media.MediaTypeVideo, 0, "avc1.64001f", "", 640, 360)) {
		t.Error("zero bitrate should never be duplicate")
	}
	// audio: label rules (dash_packager.c:329-334)
	en := mk(media.MediaTypeAudio, 128000, "mp4a.40.2", "English", 0, 0)
	de := mk(media.MediaTypeAudio, 128000, "mp4a.40.2", "Deutsch", 0, 0)
	if compareTracks(4096, en, de) {
		t.Error("different labels should not be duplicate")
	}
	if !compareTracks(4096, en, mk(media.MediaTypeAudio, 128000, "mp4a.40.2", "English", 0, 0)) {
		t.Error("same labels should be duplicate")
	}
	if !compareTracks(4096, en, mk(media.MediaTypeAudio, 128000, "mp4a.40.2", "", 0, 0)) {
		t.Error("one empty label should be duplicate")
	}
	// media type mismatch is filtered by the caller loop, but a direct
	// video-vs-audio compare must not claim duplication via the label rule
	if compareTracks(4096, a, en) {
		t.Error("video vs audio must not compare (caller filters by type)")
	}
}

func TestRemoveRedundantTracksPrefersUnlabeled(t *testing.T) {
	labeled := audioTrack(media.CodecAAC, "mp4a.40.2", 128000, 12000, 48000, 0)
	labeled.Info.Tags.Label = "English"
	labeled.Info.Tags.LangStr = "en"
	plain := audioTrack(media.CodecAAC, "mp4a.40.2", 128100, 12000, 48000, 1)
	in := [][]Track{{labeled, plain}}
	out := removeRedundantTracks(4096, in)
	if out[0][0].Info.MediaType == media.MediaTypeNone {
		t.Error("labeled track was removed; the unlabeled one must go")
	}
	if out[0][1].Info.MediaType != media.MediaTypeNone {
		t.Error("unlabeled duplicate was not removed")
	}
	// reversed order: labeled second still survives
	in2 := [][]Track{{plain, labeled}}
	out2 := removeRedundantTracks(4096, in2)
	if out2[0][1].Info.MediaType == media.MediaTypeNone {
		t.Error("labeled track was removed (reversed order)")
	}
	if out2[0][0].Info.MediaType != media.MediaTypeNone {
		t.Error("unlabeled duplicate was not removed (reversed order)")
	}
}

func TestGroupAdaptationSets(t *testing.T) {
	v1 := videoTrack(media.CodecAVC, "avc1.42c01e", 1000, 12000, 3000, 640, 360, 0)
	v2 := videoTrack(media.CodecHEVC, "hvc1.1.6.L93.B0", 2000, 12000, 3000, 640, 360, 0)
	a1 := audioTrack(media.CodecAAC, "mp4a.40.2", 128000, 12000, 48000, 0)
	a1.Info.Tags.Label = "English"
	a2 := audioTrack(media.CodecAAC, "mp4a.40.2", 96000, 12000, 48000, 1)
	a2.Info.Tags.Label = "Deutsch"
	sets := groupAdaptationSets([]Track{v1, v2, a1, a2})
	// multi-codec video splits; multi-label audio splits; video sets first
	if len(sets) != 4 {
		t.Fatalf("got %d sets, want 4 (v/avc, v/hevc, a/en, a/de)", len(sets))
	}
	if sets[0].mediaType != media.MediaTypeVideo || len(sets[0].tracks) != 1 || sets[0].tracks[0] != 0 {
		t.Errorf("set 0 = %+v, want video {0}", sets[0])
	}
	if sets[1].mediaType != media.MediaTypeVideo || sets[1].tracks[0] != 1 {
		t.Errorf("set 1 = %+v, want video {1}", sets[1])
	}
	if sets[2].mediaType != media.MediaTypeAudio || sets[2].tracks[0] != 2 {
		t.Errorf("set 2 = %+v, want audio {2}", sets[2])
	}
	if sets[3].mediaType != media.MediaTypeAudio || sets[3].tracks[0] != 3 {
		t.Errorf("set 3 = %+v, want audio {3}", sets[3])
	}

	// single-label audio groups together regardless of bitrate
	b1 := audioTrack(media.CodecAAC, "mp4a.40.2", 128000, 12000, 48000, 0)
	b1.Info.Tags.Label = "English"
	b2 := audioTrack(media.CodecAAC, "mp4a.40.2", 96000, 12000, 48000, 1)
	b2.Info.Tags.Label = "English"
	sets = groupAdaptationSets([]Track{b1, b2})
	if len(sets) != 1 || len(sets[0].tracks) != 2 {
		t.Errorf("same-label audio must group: %+v", sets)
	}

	// subtitle without a label is dropped; a second same-label subtitle is
	// dropped too (track_group_add_track early return, manifest_utils.c:623)
	s1 := Track{Info: media.MediaInfo{MediaType: media.MediaTypeSubtitle, CodecID: media.CodecWebVTT, Bitrate: 1}}
	s1.Info.Tags.Label = "English"
	s2 := Track{Info: media.MediaInfo{MediaType: media.MediaTypeSubtitle, CodecID: media.CodecWebVTT, Bitrate: 1}}
	s2.Info.Tags.Label = "English"
	s3 := Track{Info: media.MediaInfo{MediaType: media.MediaTypeSubtitle, CodecID: media.CodecWebVTT, Bitrate: 1}}
	sets = groupAdaptationSets([]Track{s1, s2, s3})
	if len(sets) != 1 || len(sets[0].tracks) != 1 {
		t.Errorf("subtitle grouping wrong: %+v", sets)
	}
	sub := Track{Info: media.MediaInfo{MediaType: media.MediaTypeSubtitle, CodecID: media.CodecWebVTT, Bitrate: 1}}
	sub.Info.Tags.Label = "Deutsch"
	sets = groupAdaptationSets([]Track{s1, sub})
	if len(sets) != 2 {
		t.Errorf("different subtitle labels must split: %+v", sets)
	}
}

func TestEAC3ChannelConfig(t *testing.T) {
	// port of dash_packager_get_eac3_channel_config (dash_packager.c:674):
	// stereo -> bits 15 and 13 -> 0xa000, printed lowercase hex.
	stereo := codec.ChFrontLeft | codec.ChFrontRight
	if got := eac3ChannelConfig(stereo); got != 0xa000 {
		t.Errorf("stereo = %#x, want 0xa000", got)
	}
	if got := eac3ChannelConfig(0); got != 0 {
		t.Errorf("empty = %#x, want 0", got)
	}
}

// TestSegmentTimelineRunLength pins the <S t d r> rendering against the C
// format strings (dash_packager.c:165-175): r counts additional repeats,
// the first item carries t only when the durations start past the clip
// start, and repeat_count 0 emits nothing.
func TestSegmentTimelineRendering(t *testing.T) {
	v := videoTrack(media.CodecAVC, "avc1.42c01e", 1000, 12000, 3000, 640, 360, 0)
	a := audioTrack(media.CodecAAC, "mp4a.40.2", 128000, 12021, 48000, 0)
	in := singleClipInput([]Track{v, a}, 12021)
	got, err := BuildMPD(DefaultConfig(), testSegConf(), "http://x/", in)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(got, "<S d=\"4000\" r=\"2\"/>\n") {
		t.Errorf("missing run-length S:\n%s", got)
	}
	if !strings.Contains(got, "<S d=\"21\"/>\n") {
		t.Errorf("missing single S:\n%s", got)
	}
	if strings.Contains(got, "presentationTimeOffset") {
		t.Error("must not emit presentationTimeOffset")
	}
	if !strings.Contains(got, "timescale=\"1000\"") {
		t.Error("timescale must be hardcoded 1000")
	}
	// init templates carry the clip spec slot (empty here) and the
	// representation id variable
	if !strings.Contains(got, "initialization=\"http://x/init-$RepresentationID$.mp4\"") {
		t.Errorf("init template wrong:\n%s", got)
	}
}

// TestSegmentTemplateFixed pins FORMAT_SEGMENT_TEMPLATE against
// VOD_DASH_MANIFEST_SEGMENT_TEMPLATE_FIXED (dash_packager.c:148-155),
// including the discontinuity-only `i<N>-` index shift (dash_packager.c:427)
// and the `c<N>-` clip spec in initialization.
func TestSegmentTemplateFixed(t *testing.T) {
	cfg := DefaultConfig()
	cfg.Format = FormatSegmentTemplate
	v := videoTrack(media.CodecAVC, "avc1.42c01e", 1000000, 8000, 3000, 640, 360, 0)
	in := Input{
		Type: media.MediaSetVOD,
		Timing: media.ClipTiming{
			Durations:       []uint32{8000, 8000},
			Times:           []uint64{0, 8000},
			TotalDuration:   16000,
			SegmentBaseTime: media.SegmentBaseTimeRelative,
		},
		UseDiscontinuity: true,
		InitialClipIndex: 0,
		Clips:            [][]Track{{v}, {v}},
	}
	got, err := BuildMPD(cfg, testSegConf(), "http://x/", in)
	if err != nil {
		t.Fatal(err)
	}
	// period 0: no shift (start 0), init with the clip-0 spec
	if !strings.Contains(got, "media=\"http://x/fragment-$Number$-$RepresentationID$.m4s\"") {
		t.Errorf("period-0 media template wrong:\n%s", got)
	}
	if !strings.Contains(got, "initialization=\"http://x/init-c1-$RepresentationID$.mp4\"") {
		t.Errorf("period-0 init template wrong:\n%s", got)
	}
	if !strings.Contains(got, "duration=\"4000\"") {
		t.Errorf("fixed duration wrong:\n%s", got)
	}
	// period 1: `i2-` shift (start 2 > relative 0), `c2-` clip spec
	if !strings.Contains(got, "<Period id=\"1\" duration=\"PT8.000S\">") {
		t.Errorf("period-1 header wrong:\n%s", got)
	}
	if !strings.Contains(got, "media=\"http://x/fragment-$Number$-i2-$RepresentationID$.m4s\"") {
		t.Errorf("period-1 media shift wrong:\n%s", got)
	}
	if !strings.Contains(got, "initialization=\"http://x/init-c2-$RepresentationID$.mp4\"") {
		t.Errorf("period-1 init clip spec wrong:\n%s", got)
	}
	if !strings.Contains(got, "startNumber=\"1\"") {
		t.Errorf("startNumber wrong:\n%s", got)
	}
}

// TestSegmentList pins FORMAT_SEGMENT_LIST against
// VOD_DASH_MANIFEST_SEGMENT_LIST_HEADER/SEGMENT_URL (dash_packager.c:182-187).
func TestSegmentList(t *testing.T) {
	cfg := DefaultConfig()
	cfg.Format = FormatSegmentList
	v := videoTrack(media.CodecAVC, "avc1.42c01e", 1000000, 9000, 3000, 640, 360, 0)
	in := singleClipInput([]Track{v}, 9000)
	in.URI = "mov"
	got, err := BuildMPD(cfg, testSegConf(), "http://x/", in)
	if err != nil {
		t.Fatal(err)
	}
	// base = tplBase + set URI + '/' (dash_packager.c:569-571)
	if !strings.Contains(got, "<SegmentList timescale=\"1000\" duration=\"4000\" startNumber=\"1\">") {
		t.Errorf("list header wrong:\n%s", got)
	}
	if !strings.Contains(got, "<Initialization sourceURL=\"http://x/mov/init-v1-x3.mp4\"/>") {
		t.Errorf("init URL wrong:\n%s", got)
	}
	for _, n := range []string{"fragment-1-v1-x3.m4s", "fragment-2-v1-x3.m4s", "fragment-3-v1-x3.m4s"} {
		if !strings.Contains(got, "<SegmentURL media=\"http://x/mov/"+n+"\"/>") {
			t.Errorf("missing segment URL %s:\n%s", n, got)
		}
	}
	if strings.Contains(got, "fragment-4-") {
		t.Errorf("only 3 segments expected:\n%s", got)
	}
}

// TestSegmentListBaseOverride pins the per-track file-URI base
// (dash_packager_get_segment_list_base_url, dash_packager.c:543-573).
func TestSegmentListBaseOverride(t *testing.T) {
	cfg := DefaultConfig()
	cfg.Format = FormatSegmentList
	v := videoTrack(media.CodecAVC, "avc1.42c01e", 1000000, 4000, 3000, 640, 360, 0)
	v.FileURI = "clip1.mp4"
	in := singleClipInput([]Track{v}, 4000)
	in.URI = "mov"
	got, err := BuildMPD(cfg, testSegConf(), "http://x/", in)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(got, "sourceURL=\"http://x/clip1.mp4/init-v1-x3.mp4\"") {
		t.Errorf("file-URI base wrong:\n%s", got)
	}
	// empty base URL: no base at all
	got, err = BuildMPD(cfg, testSegConf(), "", in)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(got, "sourceURL=\"init-v1-x3.mp4\"") {
		t.Errorf("empty base wrong:\n%s", got)
	}
}

// TestWebVTTAdaptation pins the whole-file VTT representation against
// VOD_DASH_MANIFEST_ADAPTATION_SUBTITLE_VTT (dash_packager.c:133-144).
func TestWebVTTAdaptation(t *testing.T) {
	s := Track{Info: media.MediaInfo{MediaType: media.MediaTypeSubtitle, CodecID: media.CodecWebVTT}}
	s.Info.Tags.LangStr = "en"
	s.Info.Tags.Label = "English"
	s.RFC5646Lang = "eng"
	in := singleClipInput([]Track{s}, 12000)
	got, err := BuildMPD(DefaultConfig(), testSegConf(), "http://x/", in)
	if err != nil {
		t.Fatal(err)
	}
	want := "    <AdaptationSet\n" +
		"        contentType=\"text\"\n" +
		"        lang=\"en\"\n" +
		"        label=\"English\"\n" +
		"        mimeType=\"text/vtt\">\n" +
		"      <Representation\n" +
		"          id=\"textstream_eng_0\"\n" +
		"          bandwidth=\"0\">\n" +
		"        <BaseURL>http://x/sub-.vtt</BaseURL>\n" +
		"      </Representation>\n" +
		"    </AdaptationSet>\n"
	if !strings.Contains(got, want) {
		t.Errorf("VTT block wrong, want:\n%s\ngot:\n%s", want, got)
	}
}

// TestSMPTETT pins the smpte-tt adaptation + representation headers
// (dash_packager.c:113-125).
func TestSMPTETT(t *testing.T) {
	cfg := DefaultConfig()
	cfg.SubtitleFormat = SubtitleSMPTETT
	s := Track{Info: media.MediaInfo{
		MediaType: media.MediaTypeSubtitle, CodecID: media.CodecWebVTT,
		Timescale: media.DASHTimescale, DurationMillis: 12000, Bitrate: 1,
	}}
	s.Info.Tags.LangStr = "en"
	s.Info.Tags.Label = "English"
	in := singleClipInput([]Track{s}, 12000)
	got, err := BuildMPD(cfg, testSegConf(), "http://x/", in)
	if err != nil {
		t.Fatal(err)
	}
	for _, want := range []string{
		"contentType=\"text\"",
		"mimeType=\"application/mp4\"",
		"codecs=\"stpp\"",
		"bandwidth=\"0\"",
	} {
		if !strings.Contains(got, want) {
			t.Errorf("missing %q:\n%s", want, got)
		}
	}
}

func TestNoMP4WebMMixing(t *testing.T) {
	// the SegmentTemplate is printed once per AdaptationSet from the
	// reference track (dash_packager.c:440-441), so one set uses one
	// container extension throughout.
	v1 := videoTrack(media.CodecAVC, "avc1.42c01e", 1000000, 8000, 3000, 640, 360, 0)
	v2 := videoTrack(media.CodecVP9, "vp9", 500000, 8000, 3000, 640, 360, 1)
	in := singleClipInput([]Track{v1, v2}, 8000)
	got, err := BuildMPD(DefaultConfig(), testSegConf(), "http://x/", in)
	if err != nil {
		t.Fatal(err)
	}
	// two video sets (multi-codec split): the avc set's media template
	// uses .m4s with a .mp4 init, the vp9 set uses .webm throughout
	if c := strings.Count(got, "$RepresentationID$.m4s"); c != 1 {
		t.Errorf("avc set media must use .m4s once, got %d:\n%s", c, got)
	}
	if c := strings.Count(got, "$RepresentationID$.mp4"); c != 1 {
		t.Errorf("avc set init must use .mp4 once, got %d:\n%s", c, got)
	}
	if c := strings.Count(got, "$RepresentationID$.webm"); c != 2 {
		t.Errorf("vp9 set must use .webm throughout, got %d:\n%s", c, got)
	}
}

// TestLiveHeader pins the dynamic MPD header against
// VOD_DASH_MANIFEST_HEADER_LIVE (dash_packager.c:23-39) with a fixed clock.
func TestLiveHeader(t *testing.T) {
	v := videoTrack(media.CodecAVC, "avc1.42c01e", 1000000, 12000, 3000, 640, 360, 0)
	in := singleClipInput([]Track{v}, 12000)
	in.Type = media.MediaSetLive
	// now = 1000s; the timeline is one item {t0 d4000 r3} (three
	// segments), so skipping 3 from the end lands at 0 and the delay is
	// 1000000ms -> PT1000.000S
	in.Now = unixMillis(1000000)
	got, err := BuildMPD(DefaultConfig(), testSegConf(), "http://x/", in)
	if err != nil {
		t.Fatal(err)
	}
	for _, want := range []string{
		"type=\"dynamic\"",
		"minimumUpdatePeriod=\"PT2.000S\"", // segment_duration/2
		"availabilityStartTime=\"1970-01-01T00:00:00Z\"",
		"timeShiftBufferDepth=\"PT12.000S\"",
		"minBufferTime=\"PT4.000S\"",
		"suggestedPresentationDelay=\"PT1000.000S\"",
		"schemeIdUri=\"urn:mpeg:dash:utc:direct:2014\"",
		"  <Period id=\"0\" start=\"PT0S\">",
	} {
		if !strings.Contains(got, want) {
			t.Errorf("missing %q:\n%s", want, got)
		}
	}
}

// TestAudioAdaptationLangDefaultUnd pins backlog A2b / deviation D12 at the
// exact emission site (the AUDIO_LANG AdaptationSet header in writePeriod):
// an empty resolved language prints as lang="und" (ISO 639-2 "undetermined"),
// matching the reference for Matroska sources whose "und" the engine's
// resolveLanguage maps to "" (internal/httpx/lang.go) while keeping the
// "und" label. A real language is left alone, and a track with neither lang
// nor label (MP4 "und", resolved to ("","") at parse per mp4_parser.c:531-541)
// still takes the no-lang header, so every MP4 golden stays byte-identical.
func TestAudioAdaptationLangDefaultUnd(t *testing.T) {
	build := func(lang, label string) string {
		a := audioTrack(media.CodecAAC, "mp4a.40.2", 128000, 12021, 48000, 0)
		a.Info.Tags.LangStr = lang
		a.Info.Tags.Label = label
		got, err := BuildMPD(DefaultConfig(), testSegConf(), "http://x/", singleClipInput([]Track{a}, 12021))
		if err != nil {
			t.Fatal(err)
		}
		return got
	}

	// empty resolved lang (MKV "und" after engine resolution) -> "und"
	got := build("", "und")
	if !strings.Contains(got, "lang=\"und\"\n") {
		t.Errorf("empty lang must default to und:\n%s", got)
	}
	if !strings.Contains(got, "label=\"und\"\n") {
		t.Errorf("label must be preserved:\n%s", got)
	}
	if strings.Contains(got, "lang=\"\"\n") {
		t.Errorf("must not emit an empty lang:\n%s", got)
	}

	// real language passes through untouched
	got = build("en", "English")
	if !strings.Contains(got, "lang=\"en\"\n") {
		t.Errorf("real lang must be left alone:\n%s", got)
	}
	if strings.Contains(got, "lang=\"und\"") {
		t.Errorf("real lang must not be defaulted:\n%s", got)
	}

	// neither lang nor label (MP4 "und") -> no lang/label attributes at all
	got = build("", "")
	if strings.Contains(got, "lang=") {
		t.Errorf("lang-less track must take the no-lang header:\n%s", got)
	}
	if strings.Contains(got, "label=") {
		t.Errorf("label-less track must take the no-lang header:\n%s", got)
	}
}

func TestExpandSegmentTemplate(t *testing.T) {
	got := ExpandSegmentTemplate("http://x/fragment-$Number$-$RepresentationID$.m4s", 4, "a1-x3")
	if got != "http://x/fragment-4-a1-x3.m4s" {
		t.Errorf("expansion = %q", got)
	}
	got = ExpandSegmentTemplate("http://x/init-$RepresentationID$.mp4", 1, "v1-x3")
	if got != "http://x/init-v1-x3.mp4" {
		t.Errorf("expansion = %q", got)
	}
}

// TestManifestDurationPrefersFrameExtent pins deviation D8: a container may
// declare a duration longer than the frames a track actually has (Matroska
// declares one duration for the whole file and assigns it to every track), and
// using the declared value makes the MPD advertise a segment that cannot be
// served — fragment-4-v1-x3.m4s 404s on the reference for exactly this reason.
//
// Measured source of the numbers: avc_aac.mkv video declared 12021 ms / extent
// 12000 ms; avc_aac.mp4 video declared 12000 / extent 12000 (unaffected).
func TestManifestDurationPrefersFrameExtent(t *testing.T) {
	conf := segment.DefaultConf()
	conf.SegmentDuration = 4000
	conf.CountPolicy = segment.CountLastShort
	conf.DurationsMode = segment.DurationsEstimate
	conf.ManifestDurationPolicy = segment.DurationMax

	// video: 360 frames x 3000 ticks @ 90000 = 12.000 s, declared 12.021 s.
	video := Track{
		Info: media.MediaInfo{
			MediaType: media.MediaTypeVideo, Timescale: media.DASHTimescale,
			DurationMillis: 12021, CodecID: media.CodecAVC, CodecName: "avc1",
			Bitrate: 500000, MinFrameDuration: 3000,
			Video: &media.VideoInfo{Width: 320, Height: 240},
		},
		TotalFramesDuration: 360 * 3000,
		Index:               0,
	}
	// audio: 564 frames, extent 12.032 s — longer than declared, so the declared
	// value stays authoritative and the reference's 4th segment is preserved.
	audio := Track{
		Info: media.MediaInfo{
			MediaType: media.MediaTypeAudio, Timescale: media.DASHTimescale,
			DurationMillis: 12021, CodecID: media.CodecAAC, CodecName: "mp4a",
			Bitrate: 128000, Audio: &media.AudioInfo{SampleRate: 48000},
		},
		TotalFramesDuration: 1082880,
		Index:               1,
	}
	in := singleClipInput([]Track{video, audio}, 12031)

	if got := trackDurationMillis(video); got != 12000 {
		t.Fatalf("video duration %d ms, want the frame extent 12000 (declared 12021)", got)
	}
	if got := trackDurationMillis(audio); got != 12021 {
		t.Fatalf("audio duration %d ms, want the declared 12021 (extent is longer, so it must not win)", got)
	}

	vd, err := durationsForType(conf, in, in.Clips, media.MediaTypeVideo)
	if err != nil {
		t.Fatalf("video durations: %v", err)
	}
	if vd.SegmentCount != 3 {
		t.Fatalf("video segment count %d, want 3 — a phantom 4th segment is advertised as soon as the declared duration is trusted", vd.SegmentCount)
	}
	ad, err := durationsForType(conf, in, in.Clips, media.MediaTypeAudio)
	if err != nil {
		t.Fatalf("audio durations: %v", err)
	}
	if ad.SegmentCount != 4 {
		t.Fatalf("audio segment count %d, want 4 (unchanged: the audio really has 12.032 s of frames)", ad.SegmentCount)
	}
	// The tail segment must end where the video's frames end, not 21 ms later.
	starts, ends := vd.Expand()
	wantEnd := uint64(12000) * uint64(vd.Timescale) / 1000
	if last := ends[len(ends)-1] - starts[0]; last != wantEnd {
		t.Fatalf("video timeline ends at %d ticks, want %d (12.000 s)", last, wantEnd)
	}

	// An MP4-shaped track (declared == extent) must be untouched.
	mp4Video := video
	mp4Video.Info.DurationMillis = 12000
	if got := trackDurationMillis(mp4Video); got != 12000 {
		t.Fatalf("mp4-shaped video duration %d, want 12000", got)
	}
}
