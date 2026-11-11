package start

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/playback/selection"
	"github.com/kownip/moss/internal/vodengine"
)

// fakePrefs serves stored documents by key for the one test user.
type fakePrefs map[string]string

func (p fakePrefs) Get(_ context.Context, _, key string) ([]byte, bool, error) {
	v, ok := p[key]
	return []byte(v), ok, nil
}

// failingPrefs is a store that cannot be read.
type failingPrefs struct{}

func (failingPrefs) Get(context.Context, string, string) ([]byte, bool, error) {
	return nil, false, errors.New("database is down")
}

// twoLanguageMediaInfo is a matroska file with English audio (track 1, not
// default), Japanese audio (track 2, the default), and English and Japanese
// ASS subtitles (tracks 1 and 2).
func twoLanguageMediaInfo(t *testing.T) json.RawMessage {
	t.Helper()
	audio := vodengine.AudioInfo{Channels: 2}
	raw, err := json.Marshal(vodengine.MediaInfo{
		ID:        "f1",
		Container: "matroska",
		Tracks: []vodengine.Track{
			{Index: 0, Number: 1, Type: vodengine.TrackVideo, Codec: "avc1.640028", CodecName: "h264",
				Video: &vodengine.VideoInfo{Width: 1920, Height: 1080}},
			{Index: 1, Number: 1, Type: vodengine.TrackAudio, Codec: "mp4a.40.2", CodecName: "aac", Language: "eng", Audio: &audio},
			{Index: 2, Number: 2, Type: vodengine.TrackAudio, Codec: "mp4a.40.2", CodecName: "aac", Language: "jpn", Default: true, Audio: &audio},
			{Index: 3, Number: 1, Type: vodengine.TrackSubtitle, CodecName: "ass", SubtitleFormat: "ass", Language: "eng"},
			{Index: 4, Number: 2, Type: vodengine.TrackSubtitle, CodecName: "ass", SubtitleFormat: "ass", Language: "jpn"},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	return raw
}

// chosenTracks is what a playback start answer says about the track choice.
type chosenTracks struct {
	Tracks struct {
		Audio    int `json:"audio"`
		Subtitle int `json:"subtitle"`
	} `json:"tracks"`
	Subtitle *struct {
		Language string `json:"language"`
	} `json:"subtitle"`
}

// startWithPrefs plays the two-language file. user is the signed-in user, or
// nil for a request with no identity; request is the preferences object.
func startWithPrefs(t *testing.T, prefs UserPreferences, d selection.Defaults, signedIn bool, request string) chosenTracks {
	t.Helper()
	f := probedFile("f1", "", "a.mkv")
	f.MediaInfo = twoLanguageMediaInfo(t)
	items := fakeItems{files: map[string][]catalog.VideoFile{"m1": {f}}}
	opts := []Option{WithUserPreferences(prefs), WithDefaults(selection.NewDefaultsHolder(d))}
	log := slog.New(slog.NewTextHandler(io.Discard, nil))

	if signedIn {
		ts := newServer(t, items, fakeEngine{}, log, opts...)
		return playWith(t, ts.URL, request)
	}
	// Without the test identity wrapper: a request with no signed-in user.
	mux := api.NewMux()
	New(items, fakeEngine{}, fakeSigner{}, 10*time.Minute, log, opts...).Routes(mux)
	ts := httptest.NewServer(mux)
	t.Cleanup(ts.Close)
	return playWith(t, ts.URL, request)
}

func playWith(t *testing.T, base, request string) chosenTracks {
	t.Helper()
	body := `{"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]}, "preferences": ` + request + `}`
	resp, err := http.Post(base+"/api/v1/items/m1/playback", "application/json", strings.NewReader(body))
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(resp.Body)
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("status = %d, body = %s", resp.StatusCode, raw)
	}
	var got chosenTracks
	if err := json.Unmarshal(raw, &got); err != nil {
		t.Fatal(err)
	}
	return got
}

const (
	noPrefs     = `{}`
	playbackKey = "playback"
)

func engDefaults() selection.Defaults {
	return selection.Defaults{AudioLanguage: "eng"}
}

func TestUserDocumentBeatsServerDefault(t *testing.T) {
	prefs := fakePrefs{playbackKey: `{"version":1,"audio":{"language":"jpn"}}`}
	got := startWithPrefs(t, prefs, engDefaults(), true, noPrefs)
	if got.Tracks.Audio != 2 {
		t.Errorf("audio = %d, want 2 (the Japanese track the user chose over the English default)", got.Tracks.Audio)
	}
}

func TestRequestBeatsUserDocument(t *testing.T) {
	prefs := fakePrefs{playbackKey: `{"version":1,"audio":{"language":"jpn"}}`}
	got := startWithPrefs(t, prefs, engDefaults(), true, `{"audio_languages": ["eng"]}`)
	if got.Tracks.Audio != 1 {
		t.Errorf("audio = %d, want 1 (the request's English wins over the user's Japanese)", got.Tracks.Audio)
	}
}

func TestMalformedUserDocumentIsIgnored(t *testing.T) {
	for name, doc := range map[string]string{
		"not json":              `{"version":1,`,
		"audio is a string":     `{"version":1,"audio":"jpn"}`,
		"no version":            `{"audio":{"language":"jpn"}}`,
		"unknown subtitle mode": `{"version":1,"subtitles":{"mode":"sometimes"}}`,
		"version is a string":   `{"version":"1","audio":{"language":"jpn"}}`,
	} {
		t.Run(name, func(t *testing.T) {
			prefs := fakePrefs{playbackKey: doc}
			got := startWithPrefs(t, prefs, engDefaults(), true, noPrefs)
			if got.Tracks.Audio != 1 {
				t.Errorf("audio = %d, want 1 (the server default; a malformed document is ignored)", got.Tracks.Audio)
			}
		})
	}
}

func TestMalformedUserDocumentFallsBackToLegacyKey(t *testing.T) {
	prefs := fakePrefs{
		playbackKey:      `{"version":1,"audio":"jpn"}`,
		"audio-language": `{"version":1,"language":"jpn"}`,
	}
	got := startWithPrefs(t, prefs, engDefaults(), true, noPrefs)
	if got.Tracks.Audio != 2 {
		t.Errorf("audio = %d, want 2 (the legacy audio-language key still applies)", got.Tracks.Audio)
	}
}

func TestUnreadableUserStoreIsIgnored(t *testing.T) {
	got := startWithPrefs(t, failingPrefs{}, engDefaults(), true, noPrefs)
	if got.Tracks.Audio != 1 {
		t.Errorf("audio = %d, want 1 (the server default when the store fails)", got.Tracks.Audio)
	}
}

func TestNoIdentityUsesServerDefaults(t *testing.T) {
	prefs := fakePrefs{playbackKey: `{"version":1,"audio":{"language":"jpn"}}`}
	got := startWithPrefs(t, prefs, engDefaults(), false, noPrefs)
	if got.Tracks.Audio != 1 {
		t.Errorf("audio = %d, want 1 (no signed-in user, so the user's document is not read)", got.Tracks.Audio)
	}
}

func TestOriginalMeansTheDefaultAudioTrack(t *testing.T) {
	// The server default is English, but the user asked for the file's own
	// language, which is the default track: Japanese.
	prefs := fakePrefs{playbackKey: `{"version":1,"audio":{"language":"original"}}`}
	got := startWithPrefs(t, prefs, engDefaults(), true, noPrefs)
	if got.Tracks.Audio != 2 {
		t.Errorf("audio = %d, want 2 (original resolves to the default track)", got.Tracks.Audio)
	}
}

func TestForeignOnlyShowsSubtitleWhenAudioIsForeign(t *testing.T) {
	// Japanese audio, English subtitles: the audio is not English, so the
	// English subtitle shows.
	prefs := fakePrefs{playbackKey: `{"version":1,"audio":{"language":"jpn"},"subtitles":{"mode":"foreign_only","language":"eng"}}`}
	got := startWithPrefs(t, prefs, engDefaults(), true, noPrefs)
	if got.Tracks.Audio != 2 || got.Tracks.Subtitle != 1 || got.Subtitle == nil {
		t.Errorf("tracks = %+v, subtitle = %+v; want Japanese audio and the English subtitle", got.Tracks, got.Subtitle)
	}
}

func TestForeignOnlyStaysOffWhenAudioIsTheSubtitleLanguage(t *testing.T) {
	prefs := fakePrefs{playbackKey: `{"version":1,"subtitles":{"mode":"foreign_only","language":"eng"}}`}
	got := startWithPrefs(t, prefs, engDefaults(), true, noPrefs)
	if got.Tracks.Audio != 1 || got.Tracks.Subtitle != 0 || got.Subtitle != nil {
		t.Errorf("tracks = %+v, want English audio and no subtitle", got.Tracks)
	}
}

func TestUserSubtitleModeOverridesServerDefault(t *testing.T) {
	d := selection.Defaults{SubtitleMode: "always", SubtitleLanguage: "eng"}
	prefs := fakePrefs{playbackKey: `{"version":1,"subtitles":{"mode":"off"}}`}
	got := startWithPrefs(t, prefs, d, true, noPrefs)
	if got.Tracks.Subtitle != 0 {
		t.Errorf("subtitle = %d, want none: the user's off beats the server's always", got.Tracks.Subtitle)
	}
}

func TestLegacySubtitleLanguageKeyApplies(t *testing.T) {
	// The playback document sets the mode and no language; the legacy
	// subtitle-language key supplies the language.
	prefs := fakePrefs{
		playbackKey:         `{"version":1,"subtitles":{"mode":"always"}}`,
		"subtitle-language": `{"version":1,"language":"jpn"}`,
	}
	got := startWithPrefs(t, prefs, engDefaults(), true, noPrefs)
	if got.Tracks.Subtitle != 2 {
		t.Errorf("subtitle = %d, want 2 (the Japanese track from the legacy key)", got.Tracks.Subtitle)
	}
}

func TestRequestSubtitleModeBeatsUserMode(t *testing.T) {
	prefs := fakePrefs{playbackKey: `{"version":1,"subtitles":{"mode":"off"}}`}
	got := startWithPrefs(t, prefs, selection.Defaults{SubtitleLanguage: "eng"}, true, `{"subtitle_mode": "on", "subtitle_languages": ["eng"]}`)
	if got.Tracks.Subtitle != 1 {
		t.Errorf("subtitle = %d, want 1: the request's on beats the user's off", got.Tracks.Subtitle)
	}
}

func TestSeriesLanguageDefaultsAndRequestPrecedence(t *testing.T) {
	f := probedFile("f1", "", "a.mkv")
	f.MediaInfo = twoLanguageMediaInfo(t)
	items := fakeItems{episodes: map[string][]catalog.VideoFile{"m1": {f}}, series: map[string]string{"m1": "s1"}}
	prefs := fakePrefs{playbackKey: `{"version":1,"audio":{"language":"en"},"subtitles":{"mode":"off"}}`, "series-playback-s1": `{"version":1,"audioLanguage":"ja","subtitleLanguage":"en"}`}
	ts := newServer(t, items, fakeEngine{}, nil, WithUserPreferences(prefs), WithDefaults(selection.NewDefaultsHolder(engDefaults())))
	got := playWith(t, ts.URL, noPrefs)
	if got.Tracks.Audio != 2 || got.Tracks.Subtitle != 1 {
		t.Fatalf("series defaults: audio=%d subtitle=%d", got.Tracks.Audio, got.Tracks.Subtitle)
	}
	got = playWith(t, ts.URL, `{"audio_languages":["en"],"subtitle_mode":"off"}`)
	if got.Tracks.Audio != 1 || got.Tracks.Subtitle != 0 {
		t.Fatalf("explicit choices: audio=%d subtitle=%d", got.Tracks.Audio, got.Tracks.Subtitle)
	}
	delete(prefs, "series-playback-s1")
	got = playWith(t, ts.URL, noPrefs)
	if got.Tracks.Audio != 1 || got.Tracks.Subtitle != 0 {
		t.Fatalf("account defaults: audio=%d subtitle=%d", got.Tracks.Audio, got.Tracks.Subtitle)
	}
}
