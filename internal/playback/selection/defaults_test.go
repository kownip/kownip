package selection

import (
	"testing"

	"github.com/kownip/moss/internal/vodengine"
)

// defaultsInfo has English and German audio (German is the container default)
// and English and Japanese text subtitles.
func defaultsInfo() *vodengine.MediaInfo {
	info := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
		track(2, 2, vodengine.TrackAudio, "aac", "deu"),
		track(3, 1, vodengine.TrackSubtitle, "subrip", "eng"),
		track(4, 2, vodengine.TrackSubtitle, "subrip", "jpn"),
	)
	info.Tracks[2].Default = true
	info.Tracks[3].SubtitleFormat = "srt"
	info.Tracks[4].SubtitleFormat = "srt"
	return info
}

func selectWithDefaults(t *testing.T, info *vodengine.MediaInfo, prefs Preferences, d Defaults) Selection {
	t.Helper()
	sel, err := SelectWithDefaults(info, testCaps(), testProfile(), prefs, QualityOriginal, 0, playable, d)
	if err != nil {
		t.Fatalf("SelectWithDefaults: %v", err)
	}
	return sel
}

func TestDefaultsAudio(t *testing.T) {
	info := defaultsInfo()
	tests := []struct {
		name  string
		prefs Preferences
		d     Defaults
		want  int
	}{
		{name: "built-in takes the default track", d: Defaults{}, want: 2},
		{name: "default language used when request names none", d: Defaults{AudioLanguage: "eng"}, want: 1},
		{name: "request language wins", prefs: Preferences{AudioLanguages: []string{"deu"}}, d: Defaults{AudioLanguage: "eng"}, want: 2},
		{name: "none means no language", d: Defaults{AudioLanguage: "none"}, want: 2},
		{name: "no default track takes the first", d: Defaults{AudioNoDefaultTrack: true}, want: 1},
		{name: "no default track still matches a language", d: Defaults{AudioNoDefaultTrack: true, AudioLanguage: "deu"}, want: 2},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			if sel := selectWithDefaults(t, info, tc.prefs, tc.d); sel.Audio != tc.want {
				t.Fatalf("audio = %d, want %d", sel.Audio, tc.want)
			}
		})
	}
}

func TestDefaultsSubtitles(t *testing.T) {
	info := defaultsInfo()
	// English audio: foreign_only shows the Japanese subtitle, and nothing when the
	// audio is itself Japanese.
	jpnAudio := testInfo(
		track(0, 1, vodengine.TrackVideo, "h264", "und"),
		track(1, 1, vodengine.TrackAudio, "aac", "eng"),
		track(2, 2, vodengine.TrackAudio, "aac", "jpn"),
		track(3, 1, vodengine.TrackSubtitle, "subrip", "eng"),
		track(4, 2, vodengine.TrackSubtitle, "subrip", "jpn"),
	)
	jpnAudio.Tracks[2].Default = true
	jpnAudio.Tracks[3].SubtitleFormat = "srt"
	jpnAudio.Tracks[4].SubtitleFormat = "srt"
	jpnAudio.Tracks[4].Forced = true

	tests := []struct {
		name  string
		info  *vodengine.MediaInfo
		prefs Preferences
		d     Defaults
		want  int
	}{
		{name: "built-in is off", info: info, d: Defaults{}, want: 0},
		{name: "always with language", info: info, d: Defaults{SubtitleMode: "always", SubtitleLanguage: "jpn"}, want: 2},
		{name: "always with no language takes any", info: info, d: Defaults{SubtitleMode: "always", SubtitleLanguage: "none"}, want: 1},
		{name: "request mode wins over default", info: info, prefs: Preferences{SubtitleMode: "off"}, d: Defaults{SubtitleMode: "always", SubtitleLanguage: "jpn"}, want: 0},
		{name: "request languages win over default language", info: info, prefs: Preferences{SubtitleLanguages: []string{"eng"}}, d: Defaults{SubtitleMode: "always", SubtitleLanguage: "jpn"}, want: 1},
		{name: "foreign_only shows when audio is not the subtitle language", info: info, d: Defaults{SubtitleMode: "foreign_only", SubtitleLanguage: "jpn"}, want: 2},
		{name: "foreign_only stays off when audio is the subtitle language", info: jpnAudio, d: Defaults{SubtitleMode: "foreign_only", SubtitleLanguage: "jpn"}, want: 0},
		{name: "foreign_only without a language stays off", info: info, d: Defaults{SubtitleMode: "foreign_only"}, want: 0},
		{name: "forced_only shows forced subtitles in the audio language", info: jpnAudio, d: Defaults{SubtitleMode: "forced_only"}, want: 2},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			if sel := selectWithDefaults(t, tc.info, tc.prefs, tc.d); sel.Subtitle != tc.want {
				t.Fatalf("subtitle = %d, want %d", sel.Subtitle, tc.want)
			}
		})
	}
}
