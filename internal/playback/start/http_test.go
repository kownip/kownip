package start

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/playback"
	"github.com/kownip/moss/internal/playback/selection"
	"github.com/kownip/moss/internal/vodengine"
)

const testToken = "SECRETTOKEN"

type fakeSigner struct{}

func (fakeSigner) Issue(string, time.Duration, time.Time) string { return testToken }

type fakeItems struct {
	files    map[string][]catalog.VideoFile // movie id -> live files
	episodes map[string][]catalog.VideoFile // episode id -> live files
	next     map[string]playback.NextEpisode
}

func (f fakeItems) ItemFiles(_ context.Context, id string) (ItemFiles, error) {
	if files, ok := f.files[id]; ok {
		return ItemFiles{OwnerKind: catalog.OwnerMovie, Files: files}, nil
	}
	if files, ok := f.episodes[id]; ok {
		return ItemFiles{OwnerKind: catalog.OwnerEpisode, Files: files}, nil
	}
	return ItemFiles{}, catalog.ErrNotFound
}

func (f fakeItems) NextEpisode(_ context.Context, id string) (playback.NextEpisode, bool, error) {
	next, ok := f.next[id]
	return next, ok, nil
}

type fakeEngine struct {
	caps     vodengine.Capabilities
	canServe func(*vodengine.MediaInfo, vodengine.Target) (vodengine.Verdict, error)
	locate   func(string, vodengine.Target) (string, error)
}

func (e fakeEngine) Capabilities() vodengine.Capabilities {
	if len(e.caps.Entries) == 0 {
		return vodengine.Capabilities{Entries: []vodengine.CapabilityEntry{{
			Target: vodengine.Target{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerFMP4},
			Codec:  "h264",
			Mode:   vodengine.ModeRemux,
		}}}
	}
	return e.caps
}

func (e fakeEngine) CanServe(info *vodengine.MediaInfo, t vodengine.Target) (vodengine.Verdict, error) {
	if e.canServe != nil {
		return e.canServe(info, t)
	}
	return vodengine.Verdict{OK: true}, nil
}

func (e fakeEngine) Location(id string, t vodengine.Target) (string, error) {
	if e.locate != nil {
		return e.locate(id, t)
	}
	return "hls/" + id + "/master.m3u8", nil
}

type fakeProgress struct {
	ms   int64
	ok   bool
	kind string
	id   string
}

// ResumePosition answers only for the requested kind and item id: progress is
// keyed by owner kind and item, so another item (or kind) must miss.
func (p fakeProgress) ResumePosition(_ context.Context, kind, itemID string) (int64, bool) {
	return p.ms, p.ok && kind == p.kind && itemID == p.id
}

var testMediaInfo = func() json.RawMessage {
	raw, err := json.Marshal(vodengine.MediaInfo{
		ID:        "f1",
		Container: "mp4",
		Tracks: []vodengine.Track{
			{
				Index:     0,
				Number:    1,
				Type:      vodengine.TrackVideo,
				Codec:     "avc1.640028",
				CodecName: "h264",
				Video:     &vodengine.VideoInfo{Width: 1920, Height: 1080},
			},
			{
				Index:     1,
				Number:    1,
				Type:      vodengine.TrackAudio,
				Codec:     "mp4a.40.2",
				CodecName: "aac",
				Default:   true,
				Audio:     &vodengine.AudioInfo{Channels: 2},
			},
		},
	})
	if err != nil {
		panic(err)
	}
	return raw
}()

var probedAt = time.Date(2026, 1, 1, 0, 0, 0, 0, time.UTC)

func probedFile(id, edition, relPath string) catalog.VideoFile {
	return catalog.VideoFile{
		ID:        id,
		Edition:   edition,
		RelPath:   relPath,
		MediaInfo: testMediaInfo,
		ProbedAt:  probedAt,
	}
}

func unprobedFile(id string) catalog.VideoFile {
	return catalog.VideoFile{ID: id, RelPath: "z.mkv"}
}

const validBody = `{
	"profile": {
		"protocols": ["hls"],
		"packagers": ["fmp4"],
		"video_codecs": ["h264"],
		"audio_codecs": ["aac"]
	},
	"preferences": {}
}`

func newServer(t *testing.T, items Items, engine Engine, log *slog.Logger, opts ...Option) *httptest.Server {
	t.Helper()
	if log == nil {
		log = slog.New(slog.NewTextHandler(io.Discard, nil))
	}
	mux := api.NewMux()
	New(items, engine, fakeSigner{}, 10*time.Minute, log, opts...).Routes(mux)
	ts := httptest.NewServer(mux)
	t.Cleanup(ts.Close)
	return ts
}

func post(t *testing.T, ts *httptest.Server, movieID, body string) (int, []byte) {
	t.Helper()
	resp, err := http.Post(ts.URL+"/api/v1/items/"+movieID+"/playback", "application/json", strings.NewReader(body))
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	raw, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatal(err)
	}
	return resp.StatusCode, raw
}

type errorEnvelope struct {
	Error struct {
		Code    string          `json:"code"`
		Message string          `json:"message"`
		Details json.RawMessage `json:"details"`
	} `json:"error"`
}

func decodeError(t *testing.T, raw []byte) errorEnvelope {
	t.Helper()
	var env errorEnvelope
	if err := json.Unmarshal(raw, &env); err != nil {
		t.Fatalf("decode error body %q: %v", raw, err)
	}
	return env
}

type response struct {
	URL              string                       `json:"url"`
	ExpiresAt        string                       `json:"expires_at"`
	FileID           string                       `json:"file_id"`
	Protocol         vodengine.Protocol           `json:"protocol"`
	Packager         vodengine.Packager           `json:"packager"`
	Tracks           trackSelection               `json:"tracks"`
	Unavailable      []selection.UnavailableTrack `json:"unavailable"`
	ResumePositionMS *int64                       `json:"resume_position_ms"`
	NextEpisode      *playback.NextEpisode        `json:"next_episode"`
}

func decodeResponse(t *testing.T, raw []byte) response {
	t.Helper()
	var got response
	if err := json.Unmarshal(raw, &got); err != nil {
		t.Fatalf("decode response %q: %v", raw, err)
	}
	return got
}

func TestHappyPath(t *testing.T) {
	fixed := time.Date(2026, 1, 2, 3, 4, 5, 0, time.UTC)
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, fakeEngine{}, nil, WithClock(func() time.Time { return fixed }))

	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	got := decodeResponse(t, raw)
	if want := "/video/" + testToken + "/hls/f1/master.m3u8"; got.URL != want {
		t.Errorf("url = %q, want %q", got.URL, want)
	}
	if want := fixed.Add(10 * time.Minute).Format(time.RFC3339); got.ExpiresAt != want {
		t.Errorf("expires_at = %q, want %q", got.ExpiresAt, want)
	}
	if got.FileID != "f1" {
		t.Errorf("file_id = %q, want f1", got.FileID)
	}
	if got.Protocol != vodengine.ProtocolHLS || got.Packager != vodengine.PackagerFMP4 {
		t.Errorf("target = %s/%s, want hls/fmp4", got.Protocol, got.Packager)
	}
	if got.Tracks != (trackSelection{Video: 1, Audio: 1, Subtitle: 0}) {
		t.Errorf("tracks = %+v", got.Tracks)
	}
	if got.Unavailable == nil || len(got.Unavailable) != 0 {
		t.Errorf("unavailable = %#v, want empty non-nil slice", got.Unavailable)
	}
	if !bytes.Contains(raw, []byte(`"unavailable":[]`)) {
		t.Errorf("unavailable must encode as [], body = %s", raw)
	}
	if got.ResumePositionMS != nil {
		t.Errorf("resume_position_ms = %v, want null", *got.ResumePositionMS)
	}
	if !bytes.Contains(raw, []byte(`"resume_position_ms":null`)) {
		t.Errorf("resume_position_ms must encode as null, body = %s", raw)
	}
	if got.NextEpisode != nil {
		t.Errorf("next_episode = %+v, want null for a movie", got.NextEpisode)
	}
	if !bytes.Contains(raw, []byte(`"next_episode":null`)) {
		t.Errorf("next_episode must encode as null for a movie, body = %s", raw)
	}
}

func TestEditionDefaultRule(t *testing.T) {
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {
			probedFile("f-extended", "Extended", "a.mp4"),
			probedFile("f-default", "", "b.mp4"),
		},
	}}, fakeEngine{}, nil)

	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if got := decodeResponse(t, raw); got.FileID != "f-default" {
		t.Errorf("file_id = %q, want f-default", got.FileID)
	}
}

func TestExplicitFileID(t *testing.T) {
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {
			probedFile("f1", "", "a.mp4"),
			probedFile("f2", "", "b.mp4"),
		},
	}}, fakeEngine{}, nil)

	body := `{"profile":{"protocols":["hls"],"packagers":["fmp4"]},"file_id":"f2"}`
	status, raw := post(t, ts, "m1", body)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if got := decodeResponse(t, raw); got.FileID != "f2" {
		t.Errorf("file_id = %q, want f2", got.FileID)
	}
}

func TestUnknownFileID(t *testing.T) {
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, fakeEngine{}, nil)

	body := `{"profile":{"protocols":["hls"],"packagers":["fmp4"]},"file_id":"nope"}`
	status, raw := post(t, ts, "m1", body)
	if status != http.StatusNotFound {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if code := decodeError(t, raw).Error.Code; code != "file_not_found" {
		t.Errorf("code = %q, want file_not_found", code)
	}
}

func TestUnknownMovie(t *testing.T) {
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{}}, fakeEngine{}, nil)
	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusNotFound {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if code := decodeError(t, raw).Error.Code; code != "not_found" {
		t.Errorf("code = %q, want not_found", code)
	}
}

func TestNoFiles(t *testing.T) {
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {},
	}}, fakeEngine{}, nil)
	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusConflict {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if code := decodeError(t, raw).Error.Code; code != "no_playable_file" {
		t.Errorf("code = %q, want no_playable_file", code)
	}
}

func TestUnprobed(t *testing.T) {
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {unprobedFile("f1")},
	}}, fakeEngine{}, nil)
	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusConflict {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if code := decodeError(t, raw).Error.Code; code != "not_probed" {
		t.Errorf("code = %q, want not_probed", code)
	}
}

func TestCannotPlay(t *testing.T) {
	engine := fakeEngine{canServe: func(*vodengine.MediaInfo, vodengine.Target) (vodengine.Verdict, error) {
		return vodengine.Verdict{
			OK: false,
			Tracks: []vodengine.TrackVerdict{{
				Index:  0,
				Served: false,
				Reason: vodengine.ReasonCodecUnsupportedForTarget,
			}},
		}, nil
	}}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, engine, nil)

	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusUnprocessableEntity {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	env := decodeError(t, raw)
	if env.Error.Code != "cannot_play" {
		t.Fatalf("code = %q, want cannot_play", env.Error.Code)
	}
	var details struct {
		Reasons []selection.UnavailableTrack `json:"reasons"`
	}
	if err := json.Unmarshal(env.Error.Details, &details); err != nil {
		t.Fatalf("decode details %q: %v", env.Error.Details, err)
	}
	if len(details.Reasons) != 1 {
		t.Fatalf("reasons = %#v, want one", details.Reasons)
	}
	if details.Reasons[0].Reason != string(vodengine.ReasonCodecUnsupportedForTarget) {
		t.Errorf("reason = %q", details.Reasons[0].Reason)
	}
}

func TestLocationNotFound(t *testing.T) {
	engine := fakeEngine{locate: func(string, vodengine.Target) (string, error) {
		return "", vodengine.ErrNotFound
	}}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, engine, nil)

	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusNotFound {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if code := decodeError(t, raw).Error.Code; code != "not_found" {
		t.Errorf("code = %q, want not_found", code)
	}
}

func TestMalformedJSON(t *testing.T) {
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, fakeEngine{}, nil)
	status, raw := post(t, ts, "m1", `{`)
	if status != http.StatusBadRequest {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if code := decodeError(t, raw).Error.Code; code != "invalid_json" {
		t.Errorf("code = %q, want invalid_json", code)
	}
}

func TestUnknownJSONField(t *testing.T) {
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, fakeEngine{}, nil)
	body := `{"profile":{"protocols":["hls"],"packagers":["fmp4"]},"bogus":true}`
	status, raw := post(t, ts, "m1", body)
	if status != http.StatusBadRequest {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if code := decodeError(t, raw).Error.Code; code != "invalid_json" {
		t.Errorf("code = %q, want invalid_json", code)
	}
}

func TestMissingProfile(t *testing.T) {
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, fakeEngine{}, nil)
	status, raw := post(t, ts, "m1", `{"preferences":{}}`)
	if status != http.StatusBadRequest {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if code := decodeError(t, raw).Error.Code; code != "invalid_profile" {
		t.Errorf("code = %q, want invalid_profile", code)
	}
}

func TestInvalidProfile(t *testing.T) {
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, fakeEngine{}, nil)
	status, raw := post(t, ts, "m1", `{"profile":{"protocols":[]}}`)
	if status != http.StatusBadRequest {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if code := decodeError(t, raw).Error.Code; code != "invalid_profile" {
		t.Errorf("code = %q, want invalid_profile", code)
	}
}

func TestInvalidPreferences(t *testing.T) {
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, fakeEngine{}, nil)
	body := `{"profile":{"protocols":["hls"],"packagers":["fmp4"]},"preferences":{"subtitle_mode":"sideways"}}`
	status, raw := post(t, ts, "m1", body)
	if status != http.StatusBadRequest {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if code := decodeError(t, raw).Error.Code; code != "invalid_preferences" {
		t.Errorf("code = %q, want invalid_preferences", code)
	}
}

func TestOversizeBody(t *testing.T) {
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, fakeEngine{}, nil)
	status, raw := post(t, ts, "m1", `{"profile":`+strings.Repeat(" ", api.MaxBodyBytes+1))
	if status != http.StatusRequestEntityTooLarge {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if code := decodeError(t, raw).Error.Code; code != "body_too_large" {
		t.Errorf("code = %q, want body_too_large", code)
	}
}

func TestResumePosition(t *testing.T) {
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, fakeEngine{}, nil, WithProgress(fakeProgress{
		ms: 42000, ok: true, kind: catalog.OwnerMovie, id: "m1",
	}))
	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	got := decodeResponse(t, raw)
	if got.ResumePositionMS == nil || *got.ResumePositionMS != 42000 {
		t.Errorf("resume_position_ms = %v, want 42000", got.ResumePositionMS)
	}
}

func TestResumePositionAbsent(t *testing.T) {
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, fakeEngine{}, nil, WithProgress(fakeProgress{
		ms: 42000, ok: false, kind: catalog.OwnerMovie, id: "m1",
	}))
	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if got := decodeResponse(t, raw); got.ResumePositionMS != nil {
		t.Errorf("resume_position_ms = %v, want null", *got.ResumePositionMS)
	}
}

func TestEpisodeResolution(t *testing.T) {
	ts := newServer(t, fakeItems{episodes: map[string][]catalog.VideoFile{
		"e1": {probedFile("ef1", "", "show/s01e01.mkv")},
	}}, fakeEngine{}, nil)

	status, raw := post(t, ts, "e1", validBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	got := decodeResponse(t, raw)
	if got.FileID != "ef1" {
		t.Errorf("file_id = %q, want ef1", got.FileID)
	}
	if want := "/video/" + testToken + "/hls/ef1/master.m3u8"; got.URL != want {
		t.Errorf("url = %q, want %q", got.URL, want)
	}
}

func TestMovieWinsOverEpisode(t *testing.T) {
	ts := newServer(t, fakeItems{
		files:    map[string][]catalog.VideoFile{"x": {probedFile("mf", "", "movie.mp4")}},
		episodes: map[string][]catalog.VideoFile{"x": {probedFile("ef", "", "episode.mkv")}},
	}, fakeEngine{}, nil)

	status, raw := post(t, ts, "x", validBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if got := decodeResponse(t, raw); got.FileID != "mf" {
		t.Errorf("file_id = %q, want the movie's mf", got.FileID)
	}
}

func TestEpisodeNextEpisode(t *testing.T) {
	next := playback.NextEpisode{
		ID: "e2", SeriesID: "s1", SeasonID: "se1", SeasonNumber: 1, Number: 2, Title: "Second",
	}
	ts := newServer(t, fakeItems{
		episodes: map[string][]catalog.VideoFile{
			"e1": {probedFile("ef1", "", "show/s01e01.mkv")},
			"e2": {probedFile("ef2", "", "show/s01e02.mkv")},
		},
		next: map[string]playback.NextEpisode{"e1": next},
	}, fakeEngine{}, nil)

	status, raw := post(t, ts, "e1", validBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	got := decodeResponse(t, raw)
	if got.NextEpisode == nil {
		t.Fatalf("next_episode = null, want %+v", next)
	}
	if *got.NextEpisode != next {
		t.Errorf("next_episode = %+v, want %+v", *got.NextEpisode, next)
	}

	// A last episode has no next episode, and still encodes the field as null.
	status, raw = post(t, ts, "e2", validBody)
	if status != http.StatusOK {
		t.Fatalf("last episode status = %d, body = %s", status, raw)
	}
	if got := decodeResponse(t, raw); got.NextEpisode != nil {
		t.Errorf("next_episode = %+v, want null", got.NextEpisode)
	}
	if !bytes.Contains(raw, []byte(`"next_episode":null`)) {
		t.Errorf("next_episode must encode as null, body = %s", raw)
	}
}

func TestEpisodeNeverGetsNextEpisodeForMovie(t *testing.T) {
	next := playback.NextEpisode{ID: "e2", Title: "Second"}
	ts := newServer(t, fakeItems{
		files: map[string][]catalog.VideoFile{"m1": {probedFile("f1", "", "a.mp4")}},
		next:  map[string]playback.NextEpisode{"m1": next},
	}, fakeEngine{}, nil)

	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if got := decodeResponse(t, raw); got.NextEpisode != nil {
		t.Errorf("movie next_episode = %+v, want null", got.NextEpisode)
	}
}

func TestEpisodeResumePosition(t *testing.T) {
	ts := newServer(t, fakeItems{episodes: map[string][]catalog.VideoFile{
		"e1": {probedFile("ef1", "", "show/s01e01.mkv")},
	}}, fakeEngine{}, nil, WithProgress(fakeProgress{
		ms: 9000, ok: true, kind: catalog.OwnerEpisode, id: "e1",
	}))
	status, raw := post(t, ts, "e1", validBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	got := decodeResponse(t, raw)
	if got.ResumePositionMS == nil || *got.ResumePositionMS != 9000 {
		t.Errorf("resume_position_ms = %v, want 9000", got.ResumePositionMS)
	}
}

func TestEpisodeNoFiles(t *testing.T) {
	ts := newServer(t, fakeItems{episodes: map[string][]catalog.VideoFile{"e1": {}}}, fakeEngine{}, nil)
	status, raw := post(t, ts, "e1", validBody)
	if status != http.StatusConflict {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if code := decodeError(t, raw).Error.Code; code != "no_playable_file" {
		t.Errorf("code = %q, want no_playable_file", code)
	}
}

func TestEpisodeUnprobed(t *testing.T) {
	ts := newServer(t, fakeItems{episodes: map[string][]catalog.VideoFile{
		"e1": {unprobedFile("ef1")},
	}}, fakeEngine{}, nil)
	status, raw := post(t, ts, "e1", validBody)
	if status != http.StatusConflict {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if code := decodeError(t, raw).Error.Code; code != "not_probed" {
		t.Errorf("code = %q, want not_probed", code)
	}
}

func TestTokenNeverLogged(t *testing.T) {
	var logs bytes.Buffer
	logger := slog.New(slog.NewTextHandler(&logs, nil))
	corrupt := probedFile("f1", "", "a.mp4")
	corrupt.MediaInfo = json.RawMessage(`{"tracks":`)

	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {corrupt},
	}}, fakeEngine{}, logger)

	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusInternalServerError {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if logs.Len() == 0 {
		t.Fatal("expected the internal error to be logged")
	}
	if strings.Contains(logs.String(), "/video/") {
		t.Errorf("log contains a media URL: %s", logs.String())
	}
	if strings.Contains(logs.String(), testToken) {
		t.Errorf("log contains the signing token: %s", logs.String())
	}
}
