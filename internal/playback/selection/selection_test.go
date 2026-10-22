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
	sel, err := Select(info, testCaps(), testProfile(), prefs, playable)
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
	sel, err := Select(info, testCaps(), profile, Preferences{}, playable)
	if err != nil {
		t.Fatal(err)
	}
	if sel.Video != 2 {
		t.Fatalf("video = %d, want 2", sel.Video)
	}

	profile.VideoCodecs = []string{"av1"}
	sel, err = Select(info, testCaps(), profile, Preferences{}, playable)
	if err != nil {
		t.Fatal(err)
	}
	if sel.Video != 1 {
		t.Fatalf("video = %d, want fallback to first 1", sel.Video)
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

	sel, err := Select(info, caps, testProfile(), Preferences{}, canServe)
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

	_, err := Select(info, testCaps(), testProfile(), Preferences{}, canServe)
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

	_, err := Select(info, caps, profile, Preferences{}, playable)
	if !errors.Is(err, ErrCannotPlay) {
		t.Fatalf("err = %v, want ErrCannotPlay", err)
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

	if _, err := Select(info, testCaps(), beforeProfile, beforePrefs, playable); err != nil {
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
			sel, err := Select(&info, testCaps(), testProfile(), Preferences{SubtitleMode: "on"}, playable)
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
