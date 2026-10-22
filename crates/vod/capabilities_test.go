package vod

// Table tests for the capability matrix (stage 5, docs/api.md §4).
//
// The expected matrix below is transcribed by hand from the confirmed
// Packager mapping (api.md §4) and audit §5.2, not generated from the code, so
// a table edit has to be argued in two places. The golden pins the wire form.

import (
	"bytes"
	"encoding/json"
	"errors"
	"flag"
	"os"
	"path/filepath"
	"testing"
)

var updateCapabilitiesGolden = flag.Bool("update-capabilities", false,
	"rewrite testdata/capabilities.json from the current CapabilityMatrix()")

// documentedMatrix is audit §5.2, sorted the way CapabilityMatrix() renders it.
var documentedMatrix = []struct {
	protocol Protocol
	packager Packager
	codecs   []string
}{
	{ProtocolDASH, PackagerFMP4, []string{"aac", "ac3", "ass", "dts", "eac3", "flac", "h264", "hevc", "mov_text", "mp3", "srt", "ssa", "webvtt"}},
	{ProtocolDASH, PackagerWebM, []string{"ass", "av1", "mov_text", "opus", "srt", "ssa", "vorbis", "vp8", "vp9", "webvtt"}},
	{ProtocolHLS, PackagerFMP4, []string{"aac", "ac3", "ass", "av1", "dts", "eac3", "flac", "h264", "hevc", "mov_text", "mp3", "srt", "ssa", "webvtt"}},
	{ProtocolHLS, PackagerMPEGTS, []string{"aac", "ac3", "ass", "dts", "eac3", "h264", "mov_text", "mp3", "srt", "ssa", "webvtt"}},
}

func TestCapabilitiesMatchesDocumentedMatrix(t *testing.T) {
	var want []CapabilityEntry
	for _, row := range documentedMatrix {
		for _, codec := range row.codecs {
			want = append(want, CapabilityEntry{
				Target: Target{Protocol: row.protocol, Packager: row.packager},
				Codec:  codec,
				Mode:   ModeRemux,
			})
		}
	}
	got := CapabilityMatrix()
	if got.Version != CapabilitiesVersion {
		t.Errorf("version = %d, want %d", got.Version, CapabilitiesVersion)
	}
	if len(got.Entries) != len(want) {
		t.Fatalf("entries = %d, want %d", len(got.Entries), len(want))
	}
	for i := range want {
		if got.Entries[i] != want[i] {
			t.Errorf("entry %d = %+v, want %+v", i, got.Entries[i], want[i])
		}
	}
}

func TestCapabilitiesSorted(t *testing.T) {
	got := CapabilityMatrix().Entries
	for i := 1; i < len(got); i++ {
		a, b := got[i-1], got[i]
		if a.Target.Protocol > b.Target.Protocol ||
			(a.Target.Protocol == b.Target.Protocol && a.Target.Packager > b.Target.Packager) ||
			(a.Target.Protocol == b.Target.Protocol && a.Target.Packager == b.Target.Packager && a.Codec >= b.Codec) {
			t.Fatalf("entries not sorted at %d: %+v then %+v", i, a, b)
		}
	}
}

func TestCapabilitiesGolden(t *testing.T) {
	b, err := json.MarshalIndent(CapabilityMatrix(), "", "  ")
	if err != nil {
		t.Fatalf("marshal: %v", err)
	}
	b = append(b, '\n')
	path := filepath.Join("testdata", "capabilities.json")
	if *updateCapabilitiesGolden {
		if err := os.WriteFile(path, b, 0o644); err != nil {
			t.Fatal(err)
		}
		return
	}
	want, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("golden %s missing (run: go test . -run TestCapabilitiesGolden -update-capabilities): %v", path, err)
	}
	if !bytes.Equal(b, want) {
		t.Errorf("golden %s differs:\n--- got ---\n%s\n--- want ---\n%s", path, b, want)
	}
}

func TestCanServeRejectsUnsupportedTargets(t *testing.T) {
	info := &MediaInfo{Tracks: []Track{{Index: 0, Number: 1, Type: TrackVideo, CodecName: "h264"}}}
	for _, target := range []Target{
		{Protocol: ProtocolHLS, Packager: PackagerWebM},
		{Protocol: ProtocolDASH, Packager: PackagerMPEGTS},
		{Protocol: "rtmp", Packager: PackagerFMP4},
		{},
	} {
		_, err := CanServe(info, target)
		if !errors.Is(err, ErrUnsupportedFormat) {
			t.Errorf("CanServe(%+v) error = %v, want ErrUnsupportedFormat", target, err)
		}
	}
}

func TestCanServeRejectsMissingTrackNumbers(t *testing.T) {
	info := &MediaInfo{Tracks: []Track{
		{Index: 0, Number: 1, Type: TrackVideo, CodecName: "h264"},
		{Index: 1, Number: 1, Type: TrackAudio, CodecName: "aac"},
	}}
	target := Target{Protocol: ProtocolHLS, Packager: PackagerFMP4}
	for _, bad := range []Target{
		{Protocol: target.Protocol, Packager: target.Packager, Video: 2},
		{Protocol: target.Protocol, Packager: target.Packager, Audio: 2},
		{Protocol: target.Protocol, Packager: target.Packager, Subtitle: 1},
		{Protocol: target.Protocol, Packager: target.Packager, Video: -1},
	} {
		if _, err := CanServe(info, bad); err == nil || errors.Is(err, ErrUnsupportedFormat) {
			t.Errorf("CanServe(%+v) error = %v, want a plain track-number error", bad, err)
		}
	}
}

func TestCanServePerTrackAndSelection(t *testing.T) {
	info := &MediaInfo{Tracks: []Track{
		{Index: 0, Number: 1, Type: TrackVideo, CodecName: "h264"},
		{Index: 1, Number: 1, Type: TrackAudio, CodecName: "aac"},
		{Index: 2, Number: 1, Type: TrackSubtitle, CodecName: "webvtt", SubtitleFormat: "webvtt"},
		{Index: 3, Number: 2, Type: TrackSubtitle, CodecName: "hdmv_pgs_subtitle", SubtitleFormat: "pgs"},
	}}
	target := Target{Protocol: ProtocolHLS, Packager: PackagerFMP4}

	// OnlySelected=false keeps every track listed, so the image-based
	// subtitle is in scope and makes the target not fully servable. The
	// per-track verdicts still say the A/V tracks are fine.
	v, err := CanServe(info, target)
	if err != nil {
		t.Fatal(err)
	}
	if v.OK {
		t.Errorf("OK = true, want false (an in-scope image-based subtitle is refused): %+v", v)
	}
	if !v.Tracks[0].Served || !v.Tracks[1].Served || !v.Tracks[2].Served {
		t.Errorf("served = %+v, want video/audio/webvtt served", v.Tracks)
	}
	if v.Tracks[3].Served || v.Tracks[3].Reason != ReasonSubtitleImageBased {
		t.Errorf("pgs verdict = %+v, want refused as %q", v.Tracks[3], ReasonSubtitleImageBased)
	}

	// Selecting only the servable tracks hides the image-based one.
	v, err = CanServe(info, Target{
		Protocol: ProtocolHLS, Packager: PackagerFMP4,
		Video: 1, Audio: 1, Subtitle: 1, OnlySelected: true,
	})
	if err != nil {
		t.Fatal(err)
	}
	if !v.OK {
		t.Errorf("OnlySelected OK = false, want true: %+v", v)
	}

	// Selecting the image-based subtitle makes the target unservable.
	v, err = CanServe(info, Target{
		Protocol: ProtocolHLS, Packager: PackagerFMP4,
		Video: 1, Audio: 1, Subtitle: 2, OnlySelected: true,
	})
	if err != nil {
		t.Fatal(err)
	}
	if v.OK {
		t.Errorf("OK = true for a target selecting an image-based subtitle: %+v", v)
	}
	if v.Tracks[3].Reason != ReasonSubtitleImageBased {
		t.Errorf("pgs reason = %q, want %q", v.Tracks[3].Reason, ReasonSubtitleImageBased)
	}
}

// TestCanServeEmbeddedTextSubtitles pins the phase-B1b contract: every text
// subtitle format (webvtt, srt, ass, ssa) is served — converted to WebVTT — on
// every valid target, while an image-based track stays
// subtitle_image_based. (Phase B1a pinned the opposite until the renditions
// existed.)
func TestCanServeEmbeddedTextSubtitles(t *testing.T) {
	info := &MediaInfo{Tracks: []Track{
		{Index: 0, Number: 1, Type: TrackVideo, CodecName: "h264"},
		{Index: 1, Number: 1, Type: TrackAudio, CodecName: "aac"},
		{Index: 2, Number: 1, Type: TrackSubtitle, CodecName: "subrip", SubtitleFormat: "srt"},
		{Index: 3, Number: 2, Type: TrackSubtitle, CodecName: "ass", SubtitleFormat: "ass"},
		{Index: 4, Number: 3, Type: TrackSubtitle, CodecName: "hdmv_pgs_subtitle", SubtitleFormat: "pgs"},
	}}
	for _, target := range []Target{
		{Protocol: ProtocolHLS, Packager: PackagerFMP4},
		{Protocol: ProtocolHLS, Packager: PackagerMPEGTS},
		{Protocol: ProtocolDASH, Packager: PackagerFMP4},
		{Protocol: ProtocolDASH, Packager: PackagerWebM},
	} {
		v, err := CanServe(info, target)
		if err != nil {
			t.Fatalf("CanServe(%+v): %v", target, err)
		}
		for _, i := range []int{2, 3} {
			if !v.Tracks[i].Served {
				t.Errorf("%+v track %d = %+v, want served (text subtitles are output as WebVTT)",
					target, i, v.Tracks[i])
			}
		}
		if v.Tracks[4].Served || v.Tracks[4].Reason != ReasonSubtitleImageBased {
			t.Errorf("%+v pgs = %+v, want refused as %q", target, v.Tracks[4], ReasonSubtitleImageBased)
		}
	}
}

func TestCanServeSubtitleOnlyAsset(t *testing.T) {
	info := &MediaInfo{Tracks: []Track{
		{Index: 0, Number: 1, Type: TrackSubtitle, CodecName: "webvtt", SubtitleFormat: "webvtt"},
	}}
	for _, target := range []Target{
		{Protocol: ProtocolHLS, Packager: PackagerFMP4},
		{Protocol: ProtocolDASH, Packager: PackagerFMP4},
	} {
		v, err := CanServe(info, target)
		if err != nil {
			t.Fatalf("CanServe(%+v): %v", target, err)
		}
		if v.OK {
			t.Errorf("CanServe(%+v).OK = true for a subtitle-only asset", target)
		}
		if v.Mode != ModeRemux {
			t.Errorf("mode = %q, want %q", v.Mode, ModeRemux)
		}
		if target.Protocol == ProtocolHLS {
			if v.Tracks[0].Served || v.Tracks[0].Reason != ReasonSubtitleOnly {
				t.Errorf("HLS subtitle verdict = %+v, want refused as %q", v.Tracks[0], ReasonSubtitleOnly)
			}
		} else if !v.Tracks[0].Served {
			t.Errorf("DASH subtitle verdict = %+v, want served (the MPD lists it)", v.Tracks[0])
		}
	}
}

// TestCanServeTextSubtitleFormats pins the B1b/B1c mapping for every text
// input format on every target, and that a text format this build cannot
// convert (TTML, CEA-608) is refused for the target rather than promised.
// mov_text joined the served set in task B1c.
func TestCanServeTextSubtitleFormats(t *testing.T) {
	base := func(format, codecName string) *MediaInfo {
		return &MediaInfo{Tracks: []Track{
			{Index: 0, Number: 1, Type: TrackVideo, CodecName: "h264"},
			{Index: 1, Number: 1, Type: TrackAudio, CodecName: "aac"},
			{Index: 2, Number: 1, Type: TrackSubtitle, CodecName: codecName, SubtitleFormat: format},
		}}
	}
	targets := []Target{
		{Protocol: ProtocolHLS, Packager: PackagerFMP4},
		{Protocol: ProtocolHLS, Packager: PackagerMPEGTS},
		{Protocol: ProtocolDASH, Packager: PackagerFMP4},
		{Protocol: ProtocolDASH, Packager: PackagerWebM},
	}
	for _, tc := range []struct{ format, codecName string }{
		{"webvtt", "webvtt"},
		{"srt", "subrip"},
		{"ass", "ass"},
		{"ssa", "ass"},
		{"mov_text", "mov_text"},
	} {
		for _, target := range targets {
			v, err := CanServe(base(tc.format, tc.codecName), target)
			if err != nil {
				t.Fatalf("%s %+v: %v", tc.format, target, err)
			}
			if !v.Tracks[2].Served || v.Tracks[2].Reason != "" {
				t.Errorf("%s %+v: track verdict = %+v, want served", tc.format, target, v.Tracks[2])
			}
			// The fixture's AVC/AAC tracks are not WebM codecs, so
			// dash+webm correctly reports OK=false; only the subtitle
			// verdict is format-independent.
			if target.Packager != PackagerWebM && !v.OK {
				t.Errorf("%s %+v: OK = false, want true: %+v", tc.format, target, v.Tracks)
			}
		}
	}

	// The MP4 text entries this build recognises but cannot convert are
	// refused for every target (Probe still lists them). wvtt reports the
	// "webvtt" format, which is a servable output, so it is not covered here;
	// the handler does not emit it yet (backlog B1d candidate).
	for _, format := range []string{"ttml", "cea608"} {
		info := base(format, format)
		for _, target := range targets {
			v, err := CanServe(info, target)
			if err != nil {
				t.Fatalf("%s %+v: %v", format, target, err)
			}
			if v.Tracks[2].Served || v.Tracks[2].Reason != ReasonCodecUnsupportedForTarget {
				t.Errorf("%s %+v = %+v, want refused as %q",
					format, target, v.Tracks[2], ReasonCodecUnsupportedForTarget)
			}
		}
	}
}
