package selection

import (
	"encoding/json"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/kownip/moss/internal/vodengine"
)

func testProfile() ClientProfile {
	return ClientProfile{
		Protocols:   []vodengine.Protocol{vodengine.ProtocolHLS, vodengine.ProtocolDASH},
		Packagers:   []vodengine.Packager{vodengine.PackagerFMP4, vodengine.PackagerMPEGTS, vodengine.PackagerWebM},
		VideoCodecs: []string{"h264", "hevc", "vp9", "av1"},
		AudioCodecs: []string{"aac", "opus"},
	}
}

func testCaps() vodengine.Capabilities {
	caps := vodengine.Capabilities{Version: 1}
	for _, combo := range targetOrder {
		caps.Entries = append(caps.Entries, vodengine.CapabilityEntry{
			Target: vodengine.Target{Protocol: combo.protocol, Packager: combo.packager},
			Codec:  "h264",
			Mode:   vodengine.ModeRemux,
		})
	}
	return caps
}

func playable(*vodengine.MediaInfo, vodengine.Target) (vodengine.Verdict, error) {
	return vodengine.Verdict{OK: true, Mode: vodengine.ModeRemux}, nil
}

func track(index, number int, typ vodengine.TrackType, codec, language string) vodengine.Track {
	return vodengine.Track{
		Index:     index,
		Number:    number,
		Type:      typ,
		CodecName: codec,
		Language:  language,
	}
}

func testInfo(tracks ...vodengine.Track) *vodengine.MediaInfo {
	return &vodengine.MediaInfo{ID: "test", Container: "matroska", Tracks: tracks}
}

func selectOK(t *testing.T, info *vodengine.MediaInfo, prefs Preferences) Selection {
	t.Helper()
	sel, err := Select(info, testCaps(), testProfile(), prefs, QualityOriginal, 0, playable)
	if err != nil {
		t.Fatalf("Select: %v", err)
	}
	return sel
}

func TestSelectAudioLanguage(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
		track(2, 2, vodengine.TrackAudio, "aac", "deu"),
	)
	info.Tracks[1].Default = true

	tests := []struct {
		name      string
		languages []string
		wantAudio int
	}{
		{name: "preference hit", languages: []string{"de"}, wantAudio: 2},
		{name: "three letter preference hit", languages: []string{"ger"}, wantAudio: 2},
		{name: "preference order", languages: []string{"fr", "deu", "eng"}, wantAudio: 2},
		{name: "preference miss uses default", languages: []string{"fr"}, wantAudio: 1},
		{name: "no preference uses default", wantAudio: 1},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			sel := selectOK(t, info, Preferences{AudioLanguages: tc.languages})
			if sel.Audio != tc.wantAudio || sel.Target.Audio != tc.wantAudio {
				t.Fatalf("audio = %d/target %d, want %d", sel.Audio, sel.Target.Audio, tc.wantAudio)
			}
			if sel.Target.Protocol != vodengine.ProtocolHLS || sel.Target.Packager != vodengine.PackagerFMP4 {
				t.Fatalf("target = %s+%s, want hls+fmp4", sel.Target.Protocol, sel.Target.Packager)
			}
		})
	}
}

func TestSelectAudioFallback(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
		track(2, 2, vodengine.TrackAudio, "aac", "deu"),
	)
	sel := selectOK(t, info, Preferences{})
	if sel.Audio != 1 {
		t.Fatalf("audio = %d, want first track 1", sel.Audio)
	}

	info.Tracks[2].Default = true
	sel = selectOK(t, info, Preferences{})
	if sel.Audio != 2 {
		t.Fatalf("audio = %d, want default track 2", sel.Audio)
	}
}

func TestSelectSubtitles(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
		track(2, 1, vodengine.TrackSubtitle, "subrip", "eng"),
		track(3, 2, vodengine.TrackSubtitle, "subrip", "jpn"),
	)
	info.Tracks[2].SubtitleFormat = "srt"
	info.Tracks[2].Forced = true
	info.Tracks[3].SubtitleFormat = "srt"
	info.Tracks[3].Forced = true

	tests := []struct {
		name    string
		prefs   Preferences
		wantSub int
	}{
		{name: "off", prefs: Preferences{SubtitleMode: "off"}, wantSub: 0},
		{name: "empty means off", prefs: Preferences{}, wantSub: 0},
		{name: "forced in audio language", prefs: Preferences{SubtitleMode: "forced"}, wantSub: 1},
		{name: "on with preferred language", prefs: Preferences{SubtitleMode: "on", SubtitleLanguages: []string{"jpn"}}, wantSub: 2},
		{name: "on with unknown language", prefs: Preferences{SubtitleMode: "on", SubtitleLanguages: []string{"fra"}}, wantSub: 0},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			sel := selectOK(t, info, tc.prefs)
			if sel.Subtitle != tc.wantSub || sel.Target.Subtitle != tc.wantSub {
				t.Fatalf("subtitle = %d/target %d, want %d", sel.Subtitle, sel.Target.Subtitle, tc.wantSub)
			}
		})
	}
}

func TestSelectForcedUsesChosenAudioLanguage(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
		track(2, 2, vodengine.TrackAudio, "aac", "deu"),
		track(3, 1, vodengine.TrackSubtitle, "subrip", "eng"),
		track(4, 2, vodengine.TrackSubtitle, "subrip", "deu"),
	)
	for i := range info.Tracks {
		info.Tracks[i].SubtitleFormat = "srt"
	}
	info.Tracks[3].Forced = true
	info.Tracks[4].Forced = true

	sel := selectOK(t, info, Preferences{AudioLanguages: []string{"de"}, SubtitleMode: "forced"})
	if sel.Audio != 2 || sel.Subtitle != 2 {
		t.Fatalf("audio/subtitle = %d/%d, want 2/2", sel.Audio, sel.Subtitle)
	}
}

func TestSelectImageSubtitleUnavailable(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
		track(2, 1, vodengine.TrackSubtitle, "hdmv_pgs_subtitle", "eng"),
		track(3, 2, vodengine.TrackSubtitle, "subrip", "eng"),
	)
	info.Tracks[2].SubtitleFormat = "pgs"
	info.Tracks[3].SubtitleFormat = "srt"

	sel := selectOK(t, info, Preferences{SubtitleMode: "on", SubtitleLanguages: []string{"eng"}})
	if sel.Subtitle != 2 {
		t.Fatalf("subtitle = %d, want text track 2", sel.Subtitle)
	}
	want := []UnavailableTrack{{Type: "subtitle", Number: 1, Reason: string(vodengine.ReasonSubtitleImageBased)}}
	if !reflect.DeepEqual(sel.Unavailable, want) {
		t.Fatalf("unavailable = %#v, want %#v", sel.Unavailable, want)
	}
}

func pgsTrack(index, number int, lang, raw string) vodengine.Track {
	tr := track(index, number, vodengine.TrackSubtitle, "hdmv_pgs_subtitle", lang)
	tr.SubtitleFormat = "pgs"
	tr.RawSubtitle = raw
	return tr
}

func TestSelectPGSChosenWhenRawRouteExists(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
		pgsTrack(2, 1, "eng", "sub-t1.sup"),
	)
	var served vodengine.Target
	canServe := func(_ *vodengine.MediaInfo, tg vodengine.Target) (vodengine.Verdict, error) {
		served = tg
		return vodengine.Verdict{OK: true}, nil
	}
	sel, err := Select(info, testCaps(), testProfile(), Preferences{SubtitleMode: "on", SubtitleLanguages: []string{"eng"}}, QualityOriginal, 0, canServe)
	if err != nil {
		t.Fatal(err)
	}
	if sel.Subtitle != 1 || served.Subtitle != 0 {
		t.Fatalf("subtitle = %d, target subtitle = %d, want 1 and 0", sel.Subtitle, served.Subtitle)
	}
}

func TestSelectTextBeatsPGSInSameLanguage(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
		pgsTrack(2, 1, "eng", "sub-t1.sup"),
		track(3, 2, vodengine.TrackSubtitle, "subrip", "eng"),
	)
	info.Tracks[3].SubtitleFormat = "srt"
	sel := selectOK(t, info, Preferences{SubtitleMode: "on", SubtitleLanguages: []string{"eng"}})
	if sel.Subtitle != 2 {
		t.Fatalf("subtitle = %d, want the text track 2", sel.Subtitle)
	}
}

func TestSelectPGSWithoutRawRouteSkipped(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
		pgsTrack(2, 1, "eng", ""),
	)
	sel := selectOK(t, info, Preferences{SubtitleMode: "on", SubtitleLanguages: []string{"eng"}})
	if sel.Subtitle != 0 {
		t.Fatalf("subtitle = %d, want 0", sel.Subtitle)
	}
}

func TestSelectVobSubStaysUnavailable(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
		track(2, 1, vodengine.TrackSubtitle, "dvd_subtitle", "eng"),
	)
	info.Tracks[2].SubtitleFormat = "vobsub"
	sel := selectOK(t, info, Preferences{SubtitleMode: "on", SubtitleLanguages: []string{"eng"}})
	want := []UnavailableTrack{{Type: "subtitle", Number: 1, Reason: string(vodengine.ReasonSubtitleImageBased)}}
	if sel.Subtitle != 0 || !reflect.DeepEqual(sel.Unavailable, want) {
		t.Fatalf("subtitle = %d, unavailable = %#v, want 0 and %#v", sel.Subtitle, sel.Unavailable, want)
	}
}

func TestSelectVideoCodecAndSize(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "hevc", "und"),
		track(1, 2, vodengine.TrackVideo, "h264", "und"),
		track(2, 1, vodengine.TrackAudio, "aac", "eng"),
	)
	info.Tracks[0].Video = &vodengine.VideoInfo{Width: 3840, Height: 2160}
	info.Tracks[1].Video = &vodengine.VideoInfo{Width: 1280, Height: 720}

	profile := testProfile()
	profile.MaxWidth = 1920
	profile.MaxHeight = 1080
	sel, err := Select(info, testCaps(), profile, Preferences{}, QualityOriginal, 0, playable)
	if err != nil {
		t.Fatal(err)
	}
	if sel.Video != 2 {
		t.Fatalf("video = %d, want 2", sel.Video)
	}

	// No video fits the profile: the client cannot decode either track, so a
	// remux is refused instead of returned, and the message names the codec.
	profile.VideoCodecs = []string{"av1"}
	_, err = Select(info, testCaps(), profile, Preferences{}, QualityOriginal, 0, playable)
	var cp *CannotPlayError
	if !errors.As(err, &cp) {
		t.Fatalf("err = %v, want *CannotPlayError", err)
	}
	if !strings.Contains(cp.Message, "video hevc codec") || !strings.Contains(cp.Message, "transcoding is turned off") {
		t.Fatalf("message = %q", cp.Message)
	}
	if len(cp.Reasons) != 1 || cp.Reasons[0].Type != "video" || cp.Reasons[0].Reason != string(vodengine.ReasonTranscodeUnavailable) {
		t.Fatalf("reasons = %#v", cp.Reasons)
	}
}

func TestSelectRejectsHEVCInMPEGTS(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "hevc", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
	)
	// Advertise only TS and DASH fMP4 so the attempted order is mpegts then
	// fmp4; the point is that a refused HEVC/TS verdict does not end selection.
	caps := vodengine.Capabilities{Entries: []vodengine.CapabilityEntry{
		{Target: vodengine.Target{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerMPEGTS}, Codec: "h264", Mode: vodengine.ModeRemux},
		{Target: vodengine.Target{Protocol: vodengine.ProtocolDASH, Packager: vodengine.PackagerFMP4}, Codec: "h264", Mode: vodengine.ModeRemux},
	}}
	tried := make([]vodengine.Packager, 0, 2)
	canServe := func(_ *vodengine.MediaInfo, target vodengine.Target) (vodengine.Verdict, error) {
		tried = append(tried, target.Packager)
		if target.Packager == vodengine.PackagerMPEGTS {
			return vodengine.Verdict{
				Mode: vodengine.ModeRemux,
				Tracks: []vodengine.TrackVerdict{{
					Index:  0,
					Served: false,
					Reason: vodengine.ReasonCodecUnsupportedForTarget,
				}},
			}, nil
		}
		return vodengine.Verdict{OK: true, Mode: vodengine.ModeRemux}, nil
	}

	sel, err := Select(info, caps, testProfile(), Preferences{}, QualityOriginal, 0, canServe)
	if err != nil {
		t.Fatal(err)
	}
	if sel.Target.Packager != vodengine.PackagerFMP4 {
		t.Fatalf("packager = %s, want fmp4", sel.Target.Packager)
	}
	want := []vodengine.Packager{vodengine.PackagerMPEGTS, vodengine.PackagerFMP4}
	if !reflect.DeepEqual(tried, want) {
		t.Fatalf("tried = %v, want %v", tried, want)
	}
}

func TestSelectCannotPlay(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
	)
	canServe := func(_ *vodengine.MediaInfo, target vodengine.Target) (vodengine.Verdict, error) {
		return vodengine.Verdict{
			Tracks: []vodengine.TrackVerdict{
				{Index: 0, Served: false, Reason: vodengine.ReasonCodecUnsupportedForTarget},
				{Index: 1, Served: false, Reason: vodengine.ReasonCodecUnsupportedForTarget},
			},
		}, nil
	}

	_, err := Select(info, testCaps(), testProfile(), Preferences{}, QualityOriginal, 0, canServe)
	if !errors.Is(err, ErrCannotPlay) {
		t.Fatalf("err = %v, want ErrCannotPlay", err)
	}
	var cannot *CannotPlayError
	if !errors.As(err, &cannot) {
		t.Fatalf("err = %T, want *CannotPlayError", err)
	}
	if len(cannot.Reasons) != 2 {
		t.Fatalf("reasons = %#v, want 2", cannot.Reasons)
	}
	for _, reason := range cannot.Reasons {
		if reason.Reason != string(vodengine.ReasonCodecUnsupportedForTarget) {
			t.Fatalf("reason = %q", reason.Reason)
		}
	}
}

func TestSelectNoSupportedCombination(t *testing.T) {
	info := testInfo(track(0, 1, vodengine.TrackVideo, "h264", "und"))
	profile := testProfile()
	profile.Protocols = []vodengine.Protocol{vodengine.ProtocolDASH}
	profile.Packagers = []vodengine.Packager{vodengine.PackagerWebM}
	caps := vodengine.Capabilities{Entries: []vodengine.CapabilityEntry{{
		Target: vodengine.Target{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerFMP4},
		Codec:  "h264",
		Mode:   vodengine.ModeRemux,
	}}}

	_, err := Select(info, caps, profile, Preferences{}, QualityOriginal, 0, playable)
	if !errors.Is(err, ErrCannotPlay) {
		t.Fatalf("err = %v, want ErrCannotPlay", err)
	}
}

func TestParseQuality(t *testing.T) {
	valid := map[string]Quality{
		"":         QualityOriginal,
		"original": QualityOriginal,
		"1080p":    Quality1080p,
		"720p":     Quality720p,
		"480p":     Quality480p,
	}
	for raw, want := range valid {
		t.Run("valid/"+raw, func(t *testing.T) {
			got, err := ParseQuality(raw)
			if err != nil {
				t.Fatalf("ParseQuality(%q): %v", raw, err)
			}
			if got != want {
				t.Fatalf("ParseQuality(%q) = %q, want %q", raw, got, want)
			}
		})
	}
	for _, raw := range []string{"auto", "4k", "1080P", "720"} {
		t.Run("invalid/"+raw, func(t *testing.T) {
			if _, err := ParseQuality(raw); err == nil {
				t.Fatalf("ParseQuality(%q) returned nil", raw)
			}
		})
	}
}

// transcodeCaps is the remux matrix plus the HLS transcodes an ffmpeg-backed
// engine advertises.
func transcodeCaps() vodengine.Capabilities {
	caps := testCaps()
	caps.Transcode = &vodengine.TranscodeCapabilities{
		Targets: []vodengine.Target{
			{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerFMP4},
			{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerMPEGTS},
		},
		VideoCodecs: []string{"h264"},
		AudioCodecs: []string{"aac"},
		MaxHeight:   2160,
	}
	return caps
}

// remuxOrTranscode accepts both paths, reporting the mode each represents.
func remuxOrTranscode(_ *vodengine.MediaInfo, target vodengine.Target) (vodengine.Verdict, error) {
	if target.Transcode != nil {
		return vodengine.Verdict{OK: true, Mode: vodengine.ModeTranscode}, nil
	}
	return vodengine.Verdict{OK: true, Mode: vodengine.ModeRemux}, nil
}

func TestSelectOriginalStaysRemux(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
	)
	sel, err := Select(info, transcodeCaps(), testProfile(), Preferences{}, QualityOriginal, 0, remuxOrTranscode)
	if err != nil {
		t.Fatal(err)
	}
	if sel.Mode != vodengine.ModeRemux || sel.TranscodeReason != "" {
		t.Fatalf("mode/reason = %q/%q, want remux with no reason", sel.Mode, sel.TranscodeReason)
	}
	if sel.Target.Transcode != nil {
		t.Fatalf("transcode spec = %#v, want nil for original", sel.Target.Transcode)
	}
	if sel.Target.Packager != vodengine.PackagerFMP4 {
		t.Fatalf("packager = %s, want fmp4", sel.Target.Packager)
	}
}

func TestSelectPresetForcesTranscode(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
	)
	canServe := func(_ *vodengine.MediaInfo, target vodengine.Target) (vodengine.Verdict, error) {
		if target.Transcode == nil {
			t.Error("a preset tried a remux target")
		}
		return vodengine.Verdict{OK: true, Mode: vodengine.ModeTranscode}, nil
	}
	sel, err := Select(info, transcodeCaps(), testProfile(), Preferences{}, Quality720p, 0, canServe)
	if err != nil {
		t.Fatal(err)
	}
	if sel.Mode != vodengine.ModeTranscode {
		t.Fatalf("mode = %q, want transcode", sel.Mode)
	}
	if sel.TranscodeReason != TranscodeReasonQuality {
		t.Fatalf("reason = %q, want %q", sel.TranscodeReason, TranscodeReasonQuality)
	}
	if sel.Target.Protocol != vodengine.ProtocolHLS || sel.Target.Packager != vodengine.PackagerFMP4 {
		t.Fatalf("target = %s+%s, want hls+fmp4", sel.Target.Protocol, sel.Target.Packager)
	}
	want := vodengine.TranscodeSpec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 4_000_000}
	if sel.Target.Transcode == nil || *sel.Target.Transcode != want {
		t.Fatalf("transcode = %#v, want %#v", sel.Target.Transcode, want)
	}
}

func TestSelectPresetHeightCap(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
	)
	tests := []struct {
		name          string
		quality       Quality
		profileHeight int
		wantHeight    int
		wantBitrate   uint64
	}{
		{name: "1080p", quality: Quality1080p, wantHeight: 1080, wantBitrate: 8_000_000},
		{name: "480p", quality: Quality480p, wantHeight: 480, wantBitrate: 1_500_000},
		{name: "profile is smaller", quality: Quality1080p, profileHeight: 480, wantHeight: 480, wantBitrate: 8_000_000},
		{name: "odd profile height", quality: Quality1080p, profileHeight: 721, wantHeight: 720, wantBitrate: 8_000_000},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			profile := testProfile()
			profile.MaxHeight = tc.profileHeight
			sel, err := Select(info, transcodeCaps(), profile, Preferences{}, tc.quality, 0, remuxOrTranscode)
			if err != nil {
				t.Fatal(err)
			}
			if sel.Target.Transcode == nil {
				t.Fatal("no transcode spec")
			}
			if got := sel.Target.Transcode.MaxHeight; got != tc.wantHeight {
				t.Errorf("max height = %d, want %d", got, tc.wantHeight)
			}
			if got := sel.Target.Transcode.MaxBitrateBPS; got != tc.wantBitrate {
				t.Errorf("max bitrate = %d, want %d", got, tc.wantBitrate)
			}
		})
	}
}

func TestSelectRemuxImpossibleFallsBack(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "av1", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
	)
	canServe := func(_ *vodengine.MediaInfo, target vodengine.Target) (vodengine.Verdict, error) {
		if target.Transcode != nil {
			return vodengine.Verdict{OK: true, Mode: vodengine.ModeTranscode}, nil
		}
		return vodengine.Verdict{
			Tracks: []vodengine.TrackVerdict{{
				Index:  0,
				Served: false,
				Reason: vodengine.ReasonCodecUnsupportedForTarget,
			}},
		}, nil
	}
	sel, err := Select(info, transcodeCaps(), testProfile(), Preferences{}, QualityOriginal, 0, canServe)
	if err != nil {
		t.Fatal(err)
	}
	if sel.Mode != vodengine.ModeTranscode {
		t.Fatalf("mode = %q, want transcode", sel.Mode)
	}
	if sel.TranscodeReason != TranscodeReasonCodecUnsupported {
		t.Fatalf("reason = %q, want %q", sel.TranscodeReason, TranscodeReasonCodecUnsupported)
	}
	if sel.Target.Transcode == nil {
		t.Fatal("no transcode spec")
	}
	// No preset: the engine picks the bitrate and the source height stands,
	// bounded only by the profile.
	if sel.Target.Transcode.MaxHeight != 0 || sel.Target.Transcode.MaxBitrateBPS != 0 {
		t.Fatalf("transcode = %#v, want vod's defaults", *sel.Target.Transcode)
	}
}

func TestSelectTranscodeNilKeepsBehaviour(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
	)
	sel, err := Select(info, testCaps(), testProfile(), Preferences{}, Quality720p, 0, remuxOrTranscode)
	if err != nil {
		t.Fatal(err)
	}
	if sel.Mode != vodengine.ModeRemux || sel.TranscodeReason != "" {
		t.Fatalf("mode/reason = %q/%q, want remux with no reason", sel.Mode, sel.TranscodeReason)
	}
	if sel.Target.Transcode != nil {
		t.Fatalf("transcode spec = %#v, want nil with transcoding disabled", sel.Target.Transcode)
	}
}

func TestSelectPresetWithoutTranscodeTargetKeepsRemux(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
	)
	caps := transcodeCaps()
	caps.Transcode.Targets = nil
	sel, err := Select(info, caps, testProfile(), Preferences{}, Quality720p, 0, remuxOrTranscode)
	if err != nil {
		t.Fatal(err)
	}
	if sel.Mode != vodengine.ModeRemux {
		t.Fatalf("mode = %q, want remux", sel.Mode)
	}
	if sel.Target.Transcode != nil {
		t.Fatal("transcode spec set without a transcode target")
	}
}

func TestSelectTranscodePackager(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
	)
	tests := []struct {
		name      string
		packagers []vodengine.Packager
		targets   []vodengine.Target
		want      vodengine.Packager
	}{
		{
			name:      "mpegts-only profile falls back to mpegts",
			packagers: []vodengine.Packager{vodengine.PackagerMPEGTS},
			want:      vodengine.PackagerMPEGTS,
		},
		{
			name:    "engine lists only mpegts",
			targets: []vodengine.Target{{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerMPEGTS}},
			want:    vodengine.PackagerMPEGTS,
		},
		{
			name:    "engine lists both, fmp4 wins",
			targets: transcodeCaps().Transcode.Targets,
			want:    vodengine.PackagerFMP4,
		},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			profile := testProfile()
			if tc.packagers != nil {
				profile.Packagers = tc.packagers
			}
			caps := transcodeCaps()
			if tc.targets != nil {
				caps.Transcode.Targets = tc.targets
			}
			sel, err := Select(info, caps, profile, Preferences{}, Quality720p, 0, remuxOrTranscode)
			if err != nil {
				t.Fatal(err)
			}
			if sel.Target.Packager != tc.want {
				t.Fatalf("packager = %s, want %s", sel.Target.Packager, tc.want)
			}
			if sel.Target.Protocol != vodengine.ProtocolHLS {
				t.Fatalf("protocol = %s, want hls", sel.Target.Protocol)
			}
		})
	}
}

func TestSelectTranscodePerTrackReasons(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
		track(2, 2, vodengine.TrackAudio, "aac", "deu"),
		track(3, 1, vodengine.TrackSubtitle, "hdmv_pgs_subtitle", "eng"),
	)
	info.Tracks[3].SubtitleFormat = "pgs"
	canServe := func(_ *vodengine.MediaInfo, target vodengine.Target) (vodengine.Verdict, error) {
		if target.Transcode == nil {
			return vodengine.Verdict{OK: true, Mode: vodengine.ModeRemux}, nil
		}
		return vodengine.Verdict{
			OK:   true,
			Mode: vodengine.ModeTranscode,
			Tracks: []vodengine.TrackVerdict{
				{Index: 0, Served: true, Mode: vodengine.ModeTranscode},
				{Index: 1, Served: true, Mode: vodengine.ModeTranscode},
				{Index: 2, Served: false, Reason: vodengine.ReasonNotSelected},
				{Index: 3, Served: false, Reason: vodengine.ReasonSubtitleImageBased},
			},
		}, nil
	}
	sel, err := Select(info, transcodeCaps(), testProfile(), Preferences{}, Quality720p, 0, canServe)
	if err != nil {
		t.Fatal(err)
	}
	want := []UnavailableTrack{
		{Type: "subtitle", Number: 1, Reason: string(vodengine.ReasonSubtitleImageBased)},
		{Type: "audio", Number: 2, Reason: string(vodengine.ReasonNotSelected)},
	}
	if !reflect.DeepEqual(sel.Unavailable, want) {
		t.Fatalf("unavailable = %#v, want %#v", sel.Unavailable, want)
	}
}

// burnInfo is a probe with one video track, one audio track and one PGS
// subtitle track, the shape burn-in exists for.
func burnInfo() *vodengine.MediaInfo {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
		track(2, 1, vodengine.TrackSubtitle, "hdmv_pgs_subtitle", "eng"),
	)
	info.Tracks[2].SubtitleFormat = "pgs"
	return info
}

func TestSelectBurnSubtitleForcesTranscode(t *testing.T) {
	info := burnInfo()
	// A text track the preferences would normally pick must not displace the
	// explicitly burned one.
	info.Tracks = append(info.Tracks, track(3, 2, vodengine.TrackSubtitle, "subrip", "eng"))
	info.Tracks[3].SubtitleFormat = "srt"
	prefs := Preferences{SubtitleMode: "on", SubtitleLanguages: []string{"eng"}}

	var got *vodengine.TranscodeSpec
	canServe := func(_ *vodengine.MediaInfo, target vodengine.Target) (vodengine.Verdict, error) {
		if target.Transcode == nil {
			t.Error("burn-in tried a remux target")
			return vodengine.Verdict{}, nil
		}
		if target.Subtitle != 0 {
			t.Errorf("target subtitle = %d, want 0 when the same track is burned", target.Subtitle)
		}
		got = target.Transcode
		return vodengine.Verdict{
			OK:   true,
			Mode: vodengine.ModeTranscode,
			Tracks: []vodengine.TrackVerdict{
				{Index: 0, Served: true, Mode: vodengine.ModeTranscode},
				{Index: 1, Served: true, Mode: vodengine.ModeTranscode},
				{Index: 2, Served: true, Mode: vodengine.ModeTranscode, BurnIn: true},
				{Index: 3, Served: true, Mode: vodengine.ModeRemux},
			},
		}, nil
	}

	sel, err := Select(info, transcodeCaps(), testProfile(), prefs, QualityOriginal, 1, canServe)
	if err != nil {
		t.Fatal(err)
	}
	if sel.Mode != vodengine.ModeTranscode {
		t.Fatalf("mode = %q, want transcode", sel.Mode)
	}
	if sel.TranscodeReason != TranscodeReasonBurnSubtitle {
		t.Fatalf("reason = %q, want %q", sel.TranscodeReason, TranscodeReasonBurnSubtitle)
	}
	if sel.Subtitle != 1 || sel.Target.Subtitle != 0 {
		t.Fatalf("subtitle/target subtitle = %d/%d, want 1/0", sel.Subtitle, sel.Target.Subtitle)
	}
	if got == nil {
		t.Fatal("canServe got no transcode spec")
	}
	if got.BurnSubtitle != 1 {
		t.Errorf("burn subtitle = %d, want 1", got.BurnSubtitle)
	}
	// Original quality has no preset: vod keeps the source height and bitrate.
	if got.MaxHeight != 0 || got.MaxBitrateBPS != 0 {
		t.Errorf("spec = %#v, want vod's defaults", *got)
	}
	if len(sel.Unavailable) != 0 {
		t.Fatalf("unavailable = %#v, want none: the burned track is served", sel.Unavailable)
	}
}

func TestSelectBurnSubtitleInvalidTrack(t *testing.T) {
	noSubtitles := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
	)
	tests := []struct {
		name string
		info *vodengine.MediaInfo
		burn int
	}{
		{name: "audio track number", info: noSubtitles, burn: 1},
		{name: "no such subtitle", info: burnInfo(), burn: 2},
		{name: "negative", info: burnInfo(), burn: -1},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			_, err := Select(tc.info, transcodeCaps(), testProfile(), Preferences{}, QualityOriginal, tc.burn, playable)
			if !errors.Is(err, ErrInvalidSubtitle) {
				t.Fatalf("err = %v, want ErrInvalidSubtitle", err)
			}
			if errors.Is(err, ErrCannotPlay) {
				t.Fatalf("err = %v, want a request error, not ErrCannotPlay", err)
			}
		})
	}
}

func TestSelectBurnSubtitleRefused(t *testing.T) {
	info := burnInfo()
	// A text track cannot be burned in; vod refuses it in the verdict.
	info.Tracks[2].SubtitleFormat = "srt"
	info.Tracks[2].CodecName = "subrip"

	canServe := func(_ *vodengine.MediaInfo, target vodengine.Target) (vodengine.Verdict, error) {
		if target.Transcode == nil {
			t.Error("burn-in tried a remux target")
		}
		return vodengine.Verdict{
			Mode: vodengine.ModeTranscode,
			Tracks: []vodengine.TrackVerdict{
				{Index: 0, Served: true, Mode: vodengine.ModeTranscode},
				{Index: 1, Served: true, Mode: vodengine.ModeTranscode},
				{Index: 2, Served: false, Reason: vodengine.ReasonBurnInUnsupported},
			},
		}, nil
	}

	_, err := Select(info, transcodeCaps(), testProfile(), Preferences{}, QualityOriginal, 1, canServe)
	if !errors.Is(err, ErrCannotPlay) {
		t.Fatalf("err = %v, want ErrCannotPlay", err)
	}
	var cannot *CannotPlayError
	if !errors.As(err, &cannot) {
		t.Fatalf("err = %T, want *CannotPlayError", err)
	}
	want := []UnavailableTrack{{Type: "subtitle", Number: 1, Reason: string(vodengine.ReasonBurnInUnsupported)}}
	if !reflect.DeepEqual(cannot.Reasons, want) {
		t.Fatalf("reasons = %#v, want %#v", cannot.Reasons, want)
	}
}

func TestSelectBurnSubtitleWithoutTranscode(t *testing.T) {
	_, err := Select(burnInfo(), testCaps(), testProfile(), Preferences{}, QualityOriginal, 1, playable)
	if !errors.Is(err, ErrCannotPlay) {
		t.Fatalf("err = %v, want ErrCannotPlay", err)
	}
	var cannot *CannotPlayError
	if !errors.As(err, &cannot) {
		t.Fatalf("err = %T, want *CannotPlayError", err)
	}
	want := []UnavailableTrack{{Type: "subtitle", Number: 1, Reason: string(vodengine.ReasonTranscodeUnavailable)}}
	if !reflect.DeepEqual(cannot.Reasons, want) {
		t.Fatalf("reasons = %#v, want %#v", cannot.Reasons, want)
	}
}

func TestSelectBurnSubtitleWithPreset(t *testing.T) {
	sel, err := Select(burnInfo(), transcodeCaps(), testProfile(), Preferences{}, Quality720p, 1, remuxOrTranscode)
	if err != nil {
		t.Fatal(err)
	}
	if sel.TranscodeReason != TranscodeReasonBurnSubtitle {
		t.Fatalf("reason = %q, want %q", sel.TranscodeReason, TranscodeReasonBurnSubtitle)
	}
	spec := sel.Target.Transcode
	if spec == nil {
		t.Fatal("no transcode spec")
	}
	want := vodengine.TranscodeSpec{
		VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 4_000_000, BurnSubtitle: 1,
	}
	if *spec != want {
		t.Fatalf("spec = %#v, want %#v", *spec, want)
	}
}

func TestSelectCannotPlayWithTranscode(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "hevc", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
	)
	canServe := func(_ *vodengine.MediaInfo, target vodengine.Target) (vodengine.Verdict, error) {
		reason := vodengine.ReasonCodecUnsupportedForTarget
		if target.Transcode != nil {
			reason = vodengine.ReasonHDRUnsupported
		}
		return vodengine.Verdict{
			Tracks: []vodengine.TrackVerdict{{Index: 0, Served: false, Reason: reason}},
		}, nil
	}
	_, err := Select(info, transcodeCaps(), testProfile(), Preferences{}, Quality720p, 0, canServe)
	if !errors.Is(err, ErrCannotPlay) {
		t.Fatalf("err = %v, want ErrCannotPlay", err)
	}
	var cannot *CannotPlayError
	if !errors.As(err, &cannot) {
		t.Fatalf("err = %T, want *CannotPlayError", err)
	}
	if len(cannot.Reasons) != 1 || cannot.Reasons[0].Reason != string(vodengine.ReasonCodecUnsupportedForTarget) {
		t.Fatalf("reasons = %#v, want the remux codec reason", cannot.Reasons)
	}
}

func TestSelectDoesNotMutateInputs(t *testing.T) {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
		track(2, 1, vodengine.TrackSubtitle, "subrip", "eng"),
	)
	info.Tracks[2].SubtitleFormat = "srt"
	beforeInfo := *info
	beforeTracks := append([]vodengine.Track(nil), info.Tracks...)
	beforeProfile := testProfile()
	beforePrefs := Preferences{
		AudioLanguages:    []string{"eng"},
		SubtitleLanguages: []string{"eng"},
		SubtitleMode:      "on",
	}
	profileCopy := beforeProfile
	profileCopy.Protocols = append([]vodengine.Protocol(nil), beforeProfile.Protocols...)
	profileCopy.Packagers = append([]vodengine.Packager(nil), beforeProfile.Packagers...)
	profileCopy.VideoCodecs = append([]string(nil), beforeProfile.VideoCodecs...)
	profileCopy.AudioCodecs = append([]string(nil), beforeProfile.AudioCodecs...)
	prefsCopy := beforePrefs
	prefsCopy.AudioLanguages = append([]string(nil), beforePrefs.AudioLanguages...)
	prefsCopy.SubtitleLanguages = append([]string(nil), beforePrefs.SubtitleLanguages...)

	if _, err := Select(info, testCaps(), beforeProfile, beforePrefs, QualityOriginal, 0, playable); err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(*info, beforeInfo) || !reflect.DeepEqual(info.Tracks, beforeTracks) {
		t.Fatal("MediaInfo was mutated")
	}
	if !reflect.DeepEqual(beforeProfile, profileCopy) {
		t.Fatal("ClientProfile was mutated")
	}
	if !reflect.DeepEqual(beforePrefs, prefsCopy) {
		t.Fatal("Preferences was mutated")
	}
}

func TestValidate(t *testing.T) {
	validProfile := testProfile()
	validPrefs := Preferences{SubtitleMode: "forced", AudioLanguages: []string{"eng"}}

	badProfiles := map[string]ClientProfile{
		"no protocols":     {Packagers: validProfile.Packagers},
		"unknown protocol": {Protocols: []vodengine.Protocol{"rtmp"}},
		"unknown packager": {Protocols: validProfile.Protocols, Packagers: []vodengine.Packager{"ts"}},
		"negative width":   {Protocols: validProfile.Protocols, MaxWidth: -1},
		"huge height":      {Protocols: validProfile.Protocols, MaxHeight: 100000},
		"empty codec":      {Protocols: validProfile.Protocols, VideoCodecs: []string{""}},
	}
	for name, profile := range badProfiles {
		t.Run("profile/"+name, func(t *testing.T) {
			if err := profile.Validate(); err == nil {
				t.Fatal("Validate returned nil")
			}
		})
	}
	badPrefs := map[string]Preferences{
		"unknown mode":   {SubtitleMode: "always"},
		"empty language": {AudioLanguages: []string{" "}},
		"long language":  {SubtitleLanguages: []string{"this-language-code-is-much-too-long-to-be-real"}},
	}
	for name, prefs := range badPrefs {
		t.Run("prefs/"+name, func(t *testing.T) {
			if err := prefs.Validate(); err == nil {
				t.Fatal("Validate returned nil")
			}
		})
	}
	if err := validProfile.Validate(); err != nil {
		t.Fatalf("valid profile: %v", err)
	}
	if err := validPrefs.Validate(); err != nil {
		t.Fatalf("valid prefs: %v", err)
	}
}

func TestSelectProbeCorpus(t *testing.T) {
	dir := probeDir(t)
	paths, err := filepath.Glob(filepath.Join(dir, "*.json"))
	if err != nil || len(paths) == 0 {
		t.Skipf("no probe corpus at %s", dir)
	}
	for _, path := range paths {
		t.Run(filepath.Base(path), func(t *testing.T) {
			data, err := os.ReadFile(path)
			if err != nil {
				t.Fatal(err)
			}
			var info vodengine.MediaInfo
			if err := json.Unmarshal(data, &info); err != nil {
				t.Fatalf("decode: %v", err)
			}
			// The point is that no canned shape makes Select panic; either a
			// selection or a typed refusal is fine.
			sel, err := Select(&info, testCaps(), testProfile(), Preferences{SubtitleMode: "on"}, QualityOriginal, 0, playable)
			if err != nil && !errors.Is(err, ErrCannotPlay) {
				t.Fatalf("Select: %v", err)
			}
			if err == nil && sel.Target.Protocol == "" {
				t.Fatal("selection has no protocol")
			}
		})
	}
}

// probeDir asks the module graph where the replaced vod module lives, so the
// test works in any checkout instead of pinning an absolute path.
func probeDir(t *testing.T) string {
	t.Helper()
	out, err := exec.Command("go", "list", "-m", "-f", "{{.Dir}}", "github.com/kownip/vod").Output()
	if err != nil {
		t.Skipf("vod module not available: %v", err)
	}
	dir := filepath.Join(strings.TrimSpace(string(out)), "testdata", "probe")
	if stat, err := os.Stat(dir); err != nil || !stat.IsDir() {
		t.Skipf("probe corpus not present at %s", dir)
	}
	return dir
}

// A remux the engine would serve is not enough when the client's profile does not
// list the codec: kow sends h264 and aac only, so HEVC or Opus must be transcoded.
func TestSelectTranscodesWhenTrackOutsideProfile(t *testing.T) {
	profile := testProfile()
	profile.VideoCodecs = []string{"h264"}
	profile.AudioCodecs = []string{"aac"}

	cases := []struct {
		name         string
		video, audio string
		caps         vodengine.Capabilities
		want         vodengine.Mode
	}{
		{"hevc video", "hevc", "aac", transcodeCaps(), vodengine.ModeTranscode},
		{"opus audio", "h264", "opus", transcodeCaps(), vodengine.ModeTranscode},
		{"both fit", "h264", "aac", transcodeCaps(), vodengine.ModeRemux},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			info := testInfo(
				track(0, 1, vodengine.TrackVideo, c.video, "und"),
				track(1, 1, vodengine.TrackAudio, c.audio, "eng"),
			)
			sel, err := Select(info, c.caps, profile, Preferences{}, QualityOriginal, 0, remuxOrTranscode)
			if err != nil {
				t.Fatal(err)
			}
			if sel.Mode != c.want {
				t.Fatalf("mode = %q, want %q", sel.Mode, c.want)
			}
			if c.want == vodengine.ModeTranscode && sel.TranscodeReason != TranscodeReasonCodecUnsupported {
				t.Fatalf("reason = %q, want %q", sel.TranscodeReason, TranscodeReasonCodecUnsupported)
			}
		})
	}
}

// An excluded video with no transcode available is refused, not remuxed: the
// client cannot decode the codec, so the stream would only fail on its side.
func TestSelectRefusesExcludedVideoWithoutTranscode(t *testing.T) {
	profile := testProfile()
	profile.VideoCodecs = []string{"h264"}
	profile.AudioCodecs = []string{"aac"}
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "hevc", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
	)
	for name, caps := range map[string]vodengine.Capabilities{"transcoding off": testCaps()} {
		t.Run(name, func(t *testing.T) {
			_, err := Select(info, caps, profile, Preferences{}, QualityOriginal, 0, remuxOrTranscode)
			var cp *CannotPlayError
			if !errors.As(err, &cp) {
				t.Fatalf("err = %v, want *CannotPlayError", err)
			}
			want := "This file's video hevc codec isn't supported by this client, and transcoding is turned off on the server."
			if cp.Message != want {
				t.Fatalf("message = %q, want %q", cp.Message, want)
			}
		})
	}
}

// eac3Info is the triggering file of vod's B7 follow-up: HEVC with E-AC-3 5.1.
func eac3Info() *vodengine.MediaInfo {
	audio := track(1, 1, vodengine.TrackAudio, "eac3", "eng")
	audio.Audio = &vodengine.AudioInfo{Channels: 6}
	return testInfo(track(0, 1, vodengine.TrackVideo, "hevc", "und"), audio)
}

// chromiumProfile is a client that decodes HEVC but excludes E-AC-3.
func chromiumProfile() ClientProfile {
	p := testProfile()
	p.Protocols = []vodengine.Protocol{vodengine.ProtocolHLS}
	p.Packagers = []vodengine.Packager{vodengine.PackagerFMP4}
	p.AudioCodecs = []string{"aac", "opus"}
	return p
}

func audioOnlyCaps() vodengine.Capabilities {
	caps := transcodeCaps()
	caps.Transcode.AudioOnly = []string{"aac"}
	return caps
}

// vodLike answers as vod does: the E-AC-3 remux is accepted, the full video
// transcode is refused (the HDR case), and an audio-only target is served.
func vodLike(video bool, audioOnly bool) func(*vodengine.MediaInfo, vodengine.Target) (vodengine.Verdict, error) {
	return func(_ *vodengine.MediaInfo, tg vodengine.Target) (vodengine.Verdict, error) {
		switch {
		case tg.AudioTranscode != nil:
			if !audioOnly {
				return vodengine.Verdict{Tracks: []vodengine.TrackVerdict{{Index: 1, Reason: vodengine.ReasonTranscodeUnavailable}}}, nil
			}
			return vodengine.Verdict{OK: true, Mode: vodengine.ModeTranscode}, nil
		case tg.Transcode != nil:
			if !video {
				return vodengine.Verdict{Tracks: []vodengine.TrackVerdict{{Index: 0, Reason: vodengine.ReasonHDRUnsupported}}}, nil
			}
			return vodengine.Verdict{OK: true, Mode: vodengine.ModeTranscode}, nil
		}
		return vodengine.Verdict{OK: true, Mode: vodengine.ModeRemux}, nil
	}
}

// A client that excludes E-AC-3 gets the audio converted to AAC with the video
// left as a remux, and the full video transcode is not asked for.
func TestSelectAudioOnlyForExcludedAudio(t *testing.T) {
	sel, err := Select(eac3Info(), audioOnlyCaps(), chromiumProfile(), Preferences{}, QualityOriginal, 0, vodLike(false, true))
	if err != nil {
		t.Fatal(err)
	}
	if sel.Mode != vodengine.ModeTranscode || sel.TranscodeReason != TranscodeReasonCodecUnsupported {
		t.Fatalf("mode = %q reason = %q, want transcode / codec_unsupported", sel.Mode, sel.TranscodeReason)
	}
	if sel.Target.Transcode != nil {
		t.Fatalf("full transcode requested: %+v", sel.Target.Transcode)
	}
	want := vodengine.AudioTranscodeSpec{Codec: "aac", Channels: 6, BitrateBPS: 384_000}
	if sel.Target.AudioTranscode == nil || *sel.Target.AudioTranscode != want {
		t.Fatalf("audio transcode = %+v, want %+v", sel.Target.AudioTranscode, want)
	}
	if sel.Target.Protocol != vodengine.ProtocolHLS || sel.Target.Packager != vodengine.PackagerFMP4 {
		t.Fatalf("target = %s+%s, want hls+fmp4", sel.Target.Protocol, sel.Target.Packager)
	}
}

// A refused or unavailable conversion is cannot_play: the E-AC-3 remux the
// client excluded is never returned in its place, whichever part was refused.
func TestSelectExcludedAudioNeverFallsBackToRemux(t *testing.T) {
	for name, tc := range map[string]struct {
		caps     vodengine.Capabilities
		canServe func(*vodengine.MediaInfo, vodengine.Target) (vodengine.Verdict, error)
		reason   string
	}{
		"audio-only refused, video transcode refused": {audioOnlyCaps(), vodLike(false, false), string(vodengine.ReasonHDRUnsupported)},
		"engine lists no audio-only":                  {transcodeCaps(), vodLike(false, true), string(vodengine.ReasonHDRUnsupported)},
		"transcoding off":                             {testCaps(), vodLike(true, true), "transcode_unavailable"},
	} {
		t.Run(name, func(t *testing.T) {
			sel, err := Select(eac3Info(), tc.caps, chromiumProfile(), Preferences{}, QualityOriginal, 0, tc.canServe)
			if !errors.Is(err, ErrCannotPlay) {
				t.Fatalf("err = %v, selection = %+v; want ErrCannotPlay", err, sel)
			}
			var cp *CannotPlayError
			if !errors.As(err, &cp) || len(cp.Reasons) == 0 {
				t.Fatalf("no per-track reasons: %+v", cp)
			}
			if got := cp.Reasons[0].Reason; got != tc.reason {
				t.Errorf("reason = %q, want %q", got, tc.reason)
			}
		})
	}
}

// A client that lists E-AC-3 keeps the remux, and with the video excluded too
// the full transcode (which converts the audio) is still preferred.
func TestSelectEAC3ClientsAndFullTranscode(t *testing.T) {
	safari := chromiumProfile()
	safari.AudioCodecs = []string{"aac", "ac3", "eac3"}
	sel, err := Select(eac3Info(), audioOnlyCaps(), safari, Preferences{}, QualityOriginal, 0, vodLike(true, true))
	if err != nil || sel.Mode != vodengine.ModeRemux || sel.Target.AudioTranscode != nil {
		t.Fatalf("E-AC-3 client: err = %v, selection = %+v; want a remux", err, sel)
	}

	h264Only := chromiumProfile()
	h264Only.VideoCodecs = []string{"h264"}
	sel, err = Select(eac3Info(), audioOnlyCaps(), h264Only, Preferences{}, QualityOriginal, 0, vodLike(true, true))
	if err != nil || sel.Target.Transcode == nil || sel.Target.AudioTranscode != nil {
		t.Fatalf("video excluded too: err = %v, selection = %+v; want the full transcode", err, sel)
	}
}
