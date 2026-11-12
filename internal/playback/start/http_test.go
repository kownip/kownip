package start

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/identity"
	"github.com/kownip/moss/internal/platform/secrets"
	"github.com/kownip/moss/internal/playback"
	"github.com/kownip/moss/internal/playback/selection"
	"github.com/kownip/moss/internal/playback/signedlink"
	"github.com/kownip/moss/internal/vodengine"
)

const testToken = "SECRETTOKEN"

type fakeSigner struct{}

func (fakeSigner) IssueSession(string, string, time.Duration, time.Time) string { return testToken }

// recordingSigner remembers the session claim each link was issued with.
type recordingSigner struct{ sessionIDs *[]string }

func (s recordingSigner) IssueSession(_, sessionID string, _ time.Duration, _ time.Time) string {
	*s.sessionIDs = append(*s.sessionIDs, sessionID)
	return testToken
}

// fakeSessions records each opened session and returns id, or "sess-1".
type fakeSessions struct {
	opened []OpenedSession
	id     string
	err    error
}

func (f *fakeSessions) Open(s OpenedSession, _ time.Time) (string, error) {
	f.opened = append(f.opened, s)
	if f.err != nil {
		return "", f.err
	}
	if f.id == "" {
		return "sess-1", nil
	}
	return f.id, nil
}

type fakeItems struct {
	files    map[string][]catalog.VideoFile // movie id -> live files
	episodes map[string][]catalog.VideoFile // episode id -> live files
	series   map[string]string              // episode id -> series id
	next     map[string]playback.NextEpisode
	info     map[string]ItemInfo // item id -> display data
}

func (f fakeItems) ItemFiles(_ context.Context, id string) (ItemFiles, error) {
	if files, ok := f.files[id]; ok {
		return ItemFiles{OwnerKind: catalog.OwnerMovie, Files: files, Info: f.info[id]}, nil
	}
	if files, ok := f.episodes[id]; ok {
		return ItemFiles{OwnerKind: catalog.OwnerEpisode, SeriesID: f.series[id], Files: files, Info: f.info[id]}, nil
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

// fakeAdmission records calls and answers with a canned decision.
type fakeAdmission struct {
	admit func(id string, spec *vodengine.TranscodeSpec) (time.Duration, bool)
	calls int
	ids   []string
}

func (f *fakeAdmission) Admit(id string, spec *vodengine.TranscodeSpec) (time.Duration, bool) {
	f.calls++
	f.ids = append(f.ids, id)
	if f.admit != nil {
		return f.admit(id, spec)
	}
	return 0, true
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

// testUserID is the signed-in user every request in these tests belongs to.
const testUserID = "local"

func newServer(t *testing.T, items Items, engine Engine, log *slog.Logger, opts ...Option) *httptest.Server {
	t.Helper()
	return newServerWith(t, items, engine, log, fakeSigner{}, opts...)
}

func newServerWith(t *testing.T, items Items, engine Engine, log *slog.Logger, signer Signer, opts ...Option) *httptest.Server {
	t.Helper()
	if log == nil {
		log = slog.New(slog.NewTextHandler(io.Discard, nil))
	}
	mux := api.NewMux()
	New(items, engine, signer, 10*time.Minute, log, opts...).Routes(mux)
	ts := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mux.ServeHTTP(w, r.WithContext(identity.WithUser(r.Context(), identity.User{ID: testUserID})))
	}))
	t.Cleanup(ts.Close)
	return ts
}

func post(t *testing.T, ts *httptest.Server, movieID, body string) (int, []byte) {
	t.Helper()
	resp, raw := postFull(t, ts, movieID, body)
	return resp.StatusCode, raw
}

func postFull(t *testing.T, ts *httptest.Server, movieID, body string) (*http.Response, []byte) {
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
	return resp, raw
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
	Mode             vodengine.Mode               `json:"mode"`
	TranscodeReason  selection.TranscodeReason    `json:"transcode_reason"`
	Tracks           trackSelection               `json:"tracks"`
	Processing       trackProcessing              `json:"processing"`
	Subtitle         *subtitleRef                 `json:"subtitle"`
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
	if got.Mode != vodengine.ModeRemux {
		t.Errorf("mode = %q, want remux", got.Mode)
	}
	if got.Processing != (trackProcessing{Video: vodengine.ModeRemux, Audio: vodengine.ModeRemux}) {
		t.Errorf("processing = %+v, want both remuxed", got.Processing)
	}
	if got.TranscodeReason != "" {
		t.Errorf("transcode_reason = %q, want none", got.TranscodeReason)
	}
	if !bytes.Contains(raw, []byte(`"mode":"remux"`)) {
		t.Errorf("mode must always be present, body = %s", raw)
	}
	if got.Tracks != (trackSelection{Video: 1, Audio: 1, Subtitle: 0}) {
		t.Errorf("tracks = %+v", got.Tracks)
	}
	if got.Subtitle != nil {
		t.Errorf("subtitle = %+v, want null with no subtitle chosen", got.Subtitle)
	}
	if !bytes.Contains(raw, []byte(`"subtitle":null`)) {
		t.Errorf("subtitle must encode as null with no subtitle chosen, body = %s", raw)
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

// fakeProber answers ProbeNow with a fixed result and records the calls.
type fakeProber struct {
	file  catalog.VideoFile
	err   error
	block bool // wait for ctx instead of answering
	calls []string
}

func (p *fakeProber) ProbeNow(ctx context.Context, id string) (catalog.VideoFile, error) {
	p.calls = append(p.calls, id)
	if p.block {
		<-ctx.Done()
		return catalog.VideoFile{}, ctx.Err()
	}
	return p.file, p.err
}

func TestUnprobedProbedOnDemand(t *testing.T) {
	prober := &fakeProber{file: probedFile("f1", "", "z.mkv")}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {unprobedFile("f1")},
	}}, fakeEngine{}, nil, WithProber(prober, time.Second))
	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if !reflect.DeepEqual(prober.calls, []string{"f1"}) {
		t.Errorf("probe calls = %v, want [f1]", prober.calls)
	}
}

func TestProbedFileIsNotProbedAgain(t *testing.T) {
	prober := &fakeProber{}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mkv"), unprobedFile("f2")},
	}}, fakeEngine{}, nil, WithProber(prober, time.Second))
	if status, raw := post(t, ts, "m1", validBody); status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if len(prober.calls) != 0 {
		t.Errorf("probe calls = %v, want none", prober.calls)
	}
}

func TestProbeFailedEveryAttempt(t *testing.T) {
	prober := &fakeProber{err: errors.New("moov atom not found")}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {unprobedFile("f1")},
	}}, fakeEngine{}, nil, WithProber(prober, time.Second))
	for i := 0; i < 2; i++ {
		status, raw := post(t, ts, "m1", validBody)
		if status != http.StatusUnprocessableEntity {
			t.Fatalf("attempt %d: status = %d, body = %s", i, status, raw)
		}
		if code := decodeError(t, raw).Error.Code; code != "probe_failed" {
			t.Errorf("code = %q, want probe_failed", code)
		}
		if strings.Contains(string(raw), "moov") {
			t.Errorf("body leaks the probe error: %s", raw)
		}
	}
	if len(prober.calls) != 2 {
		t.Errorf("probe calls = %d, want 2 (a retry on every play)", len(prober.calls))
	}
}

func TestProbeTimeout(t *testing.T) {
	prober := &fakeProber{block: true}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {unprobedFile("f1")},
	}}, fakeEngine{}, nil, WithProber(prober, 20*time.Millisecond))
	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusServiceUnavailable {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if code := decodeError(t, raw).Error.Code; code != "probe_timeout" {
		t.Errorf("code = %q, want probe_timeout", code)
	}
}

func TestProbeSupersededFileFails(t *testing.T) {
	// The file changed while it was probed: ProbeNow hands back the row
	// without a result.
	prober := &fakeProber{file: unprobedFile("f1")}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {unprobedFile("f1")},
	}}, fakeEngine{}, nil, WithProber(prober, time.Second))
	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusUnprocessableEntity {
		t.Fatalf("status = %d, body = %s", status, raw)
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

// subtitleMediaInfo is a probe with one video track, one audio track and the
// given subtitle track as the only subtitle.
func subtitleMediaInfo(t *testing.T, container string, sub vodengine.Track) json.RawMessage {
	t.Helper()
	raw, err := json.Marshal(vodengine.MediaInfo{
		ID:        "f1",
		Container: container,
		Tracks: []vodengine.Track{
			{Index: 0, Number: 1, Type: vodengine.TrackVideo, Codec: "avc1.640028", CodecName: "h264",
				Video: &vodengine.VideoInfo{Width: 1920, Height: 1080}},
			{Index: 1, Number: 1, Type: vodengine.TrackAudio, Codec: "mp4a.40.2", CodecName: "aac",
				Default: true, Audio: &vodengine.AudioInfo{Channels: 2}},
			sub,
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	return raw
}

// subtitleTrack is the first subtitle track (Number 1) of the given format.
func subtitleTrack(format, language string) vodengine.Track {
	return vodengine.Track{
		Index: 2, Number: 1, Type: vodengine.TrackSubtitle, CodecName: format,
		SubtitleFormat: format, Language: language,
	}
}

// subtitleBody asks for the first subtitle track by language, the way a client
// with subtitle_mode "on" does.
const subtitleBody = `{
	"profile": {
		"protocols": ["hls"],
		"packagers": ["fmp4"],
		"video_codecs": ["h264"],
		"audio_codecs": ["aac"]
	},
	"preferences": {"subtitle_mode": "on", "subtitle_languages": ["eng"]}
}`

func TestExplicitSubtitleTrack(t *testing.T) {
	first := subtitleTrack("ass", "eng")
	second := subtitleTrack("ass", "eng")
	second.Index, second.Number = 3, 2
	f := probedFile("f1", "", "a.mkv")
	var info vodengine.MediaInfo
	if err := json.Unmarshal(subtitleMediaInfo(t, "matroska", first), &info); err != nil {
		t.Fatal(err)
	}
	info.Tracks = append(info.Tracks, second)
	var err error
	f.MediaInfo, err = json.Marshal(info)
	if err != nil {
		t.Fatal(err)
	}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{"m1": {f}}}, fakeEngine{}, nil)
	profile := `"profile":{"protocols":["hls"],"packagers":["fmp4"],"video_codecs":["h264"],"audio_codecs":["aac"]}`
	status, raw := post(t, ts, "m1", `{`+profile+`,"subtitle_track":2,"preferences":{"subtitle_mode":"off"}}`)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	var response struct {
		Tracks struct {
			Subtitle int `json:"subtitle"`
		} `json:"tracks"`
		Subtitle struct {
			URL string `json:"url"`
		} `json:"subtitle"`
	}
	if err := json.Unmarshal(raw, &response); err != nil {
		t.Fatal(err)
	}
	if response.Tracks.Subtitle != 2 || !strings.HasSuffix(response.Subtitle.URL, "/sub-t2.ass") {
		t.Fatalf("wrong subtitle returned: %s", raw)
	}
	for _, extra := range []string{`"subtitle_track":0`, `"subtitle_track":3`, `"subtitle_track":2,"burn_subtitle":1`} {
		status, raw := post(t, ts, "m1", `{`+profile+`,`+extra+`}`)
		if status != http.StatusBadRequest || decodeError(t, raw).Error.Code != "invalid_subtitle" {
			t.Fatalf("%s: status = %d, body = %s", extra, status, raw)
		}
	}
}

func TestSubtitleASS(t *testing.T) {
	fixed := time.Date(2026, 1, 2, 3, 4, 5, 0, time.UTC)
	f := probedFile("f1", "", "a.mkv")
	f.MediaInfo = subtitleMediaInfo(t, "matroska", subtitleTrack("ass", "eng"))
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{"m1": {f}}},
		fakeEngine{locate: func(id string, _ vodengine.Target) (string, error) {
			return "hlsfmp4/" + id + "/master-v1-a1-t1.m3u8", nil
		}}, nil, WithClock(func() time.Time { return fixed }))

	status, raw := post(t, ts, "m1", subtitleBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	got := decodeResponse(t, raw)
	if want := "/video/" + testToken + "/hlsfmp4/f1/master-v1-a1-t1.m3u8"; got.URL != want {
		t.Errorf("url = %q, want %q", got.URL, want)
	}
	if got.Tracks.Subtitle != 1 {
		t.Fatalf("tracks.subtitle = %d, want 1", got.Tracks.Subtitle)
	}
	if got.Subtitle == nil {
		t.Fatalf("subtitle = null, want the ASS track, body = %s", raw)
	}
	want := subtitleRef{
		Number:   1,
		Format:   "ass",
		Codec:    "ass",
		Language: "eng",
		URL:      "/video/" + testToken + "/hlsfmp4/f1/sub-t1.ass",
	}
	if *got.Subtitle != want {
		t.Errorf("subtitle = %+v, want %+v", *got.Subtitle, want)
	}
	if want := fixed.Add(10 * time.Minute).Format(time.RFC3339); got.ExpiresAt != want {
		t.Errorf("expires_at = %q, want %q", got.ExpiresAt, want)
	}
}

func pgsTrack(raw string) vodengine.Track {
	tr := subtitleTrack("pgs", "eng")
	tr.RawSubtitle = raw
	return tr
}

func TestSubtitlePGS(t *testing.T) {
	f := probedFile("f1", "", "a.mkv")
	f.MediaInfo = subtitleMediaInfo(t, "matroska", pgsTrack("sub-t1.sup"))
	var served vodengine.Target
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{"m1": {f}}},
		fakeEngine{locate: func(id string, target vodengine.Target) (string, error) {
			served = target
			return "hlsfmp4/" + id + "/master-v1-a1-t1.m3u8", nil
		}}, nil)

	status, raw := post(t, ts, "m1", subtitleBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	got := decodeResponse(t, raw)
	if got.Tracks.Subtitle != 1 {
		t.Errorf("tracks.subtitle = %d, want 1", got.Tracks.Subtitle)
	}
	if served.Subtitle != 0 {
		t.Errorf("engine target subtitle = %d, want 0: the raw route is not part of the manifest", served.Subtitle)
	}
	want := subtitleRef{
		Number:   1,
		Format:   "pgs",
		Codec:    "pgs",
		Language: "eng",
		URL:      "/video/" + testToken + "/hlsfmp4/f1/sub-t1.sup",
	}
	if got.Subtitle == nil || *got.Subtitle != want {
		t.Errorf("subtitle = %+v, want %+v", got.Subtitle, want)
	}
}

// TestSubtitlePGSWithoutRawRouteIsNull covers PGS that vod refuses (MP4):
// Track.RawSubtitle is empty, so there is nothing to hand the client.
func TestSubtitlePGSWithoutRawRouteIsNull(t *testing.T) {
	f := probedFile("f1", "", "a.mp4")
	f.MediaInfo = subtitleMediaInfo(t, "mp4", pgsTrack(""))
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{"m1": {f}}},
		fakeEngine{locate: func(id string, _ vodengine.Target) (string, error) {
			return "hlsfmp4/" + id + "/master-v1-a1-t1.m3u8", nil
		}}, nil)

	status, raw := post(t, ts, "m1", subtitleBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if !bytes.Contains(raw, []byte(`"subtitle":null`)) {
		t.Errorf("subtitle must be null, body = %s", raw)
	}
	if got := decodeResponse(t, raw); got.Tracks.Subtitle != 0 {
		t.Errorf("tracks.subtitle = %d, want 0", got.Tracks.Subtitle)
	}
}

// TestSubtitleURLFollowsProtocol checks that the .ass URL lands in the same
// directory as the manifest for every protocol and packager selection can pick.
func TestSubtitleURLFollowsProtocol(t *testing.T) {
	tests := []struct {
		name     string
		protocol string
		packager string
		caps     vodengine.Capabilities
		location string // what the engine returns for the chosen target
		assDir   string // directory the .ass document must sit in
	}{
		{
			name: "hls fmp4", protocol: "hls", packager: "fmp4",
			location: "hlsfmp4/f1/master-v1-a1-t1.m3u8", assDir: "hlsfmp4/f1",
		},
		{
			name: "hls mpegts", protocol: "hls", packager: "mpegts",
			caps: vodengine.Capabilities{Entries: []vodengine.CapabilityEntry{{
				Target: vodengine.Target{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerMPEGTS},
				Codec:  "h264", Mode: vodengine.ModeRemux,
			}}},
			location: "hls/f1/master-v1-a1-t1.m3u8", assDir: "hls/f1",
		},
		{
			name: "dash fmp4", protocol: "dash", packager: "fmp4",
			caps: vodengine.Capabilities{Entries: []vodengine.CapabilityEntry{{
				Target: vodengine.Target{Protocol: vodengine.ProtocolDASH, Packager: vodengine.PackagerFMP4},
				Codec:  "h264", Mode: vodengine.ModeRemux,
			}}},
			location: "dash/f1/manifest-v1-a1-t1.mpd", assDir: "dash/f1",
		},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			f := probedFile("f1", "", "a.mkv")
			f.MediaInfo = subtitleMediaInfo(t, "matroska", subtitleTrack("ass", "eng"))
			ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{"m1": {f}}},
				fakeEngine{caps: tc.caps, locate: func(string, vodengine.Target) (string, error) {
					return tc.location, nil
				}}, nil)
			body := fmt.Sprintf(`{
				"profile": {"protocols": [%q], "packagers": [%q], "video_codecs": ["h264"], "audio_codecs": ["aac"]},
				"preferences": {"subtitle_mode": "on", "subtitle_languages": ["eng"]}
			}`, tc.protocol, tc.packager)

			status, raw := post(t, ts, "m1", body)
			if status != http.StatusOK {
				t.Fatalf("status = %d, body = %s", status, raw)
			}
			got := decodeResponse(t, raw)
			if got.Subtitle == nil {
				t.Fatalf("subtitle = null, body = %s", raw)
			}
			if want := "/video/" + testToken + "/" + tc.location; got.URL != want {
				t.Errorf("url = %q, want %q", got.URL, want)
			}
			if want := "/video/" + testToken + "/" + tc.assDir + "/sub-t1.ass"; got.Subtitle.URL != want {
				t.Errorf("subtitle.url = %q, want %q", got.Subtitle.URL, want)
			}
		})
	}
}

// TestSubtitleURLPassesSignedLink uses the real signer so the .ass URL is
// checked by the same middleware that serves /video/, not by a token compare.
func TestSubtitleURLPassesSignedLink(t *testing.T) {
	signer, err := signedlink.New(secrets.New("subtitle-test-signing-key-0123456789"))
	if err != nil {
		t.Fatal(err)
	}
	f := probedFile("f1", "", "a.mkv")
	f.MediaInfo = subtitleMediaInfo(t, "matroska", subtitleTrack("ass", "eng"))
	engine := fakeEngine{locate: func(id string, _ vodengine.Target) (string, error) {
		return "hlsfmp4/" + id + "/master-v1-a1-t1.m3u8", nil
	}}
	mux := api.NewMux()
	New(fakeItems{files: map[string][]catalog.VideoFile{"m1": {f}}}, engine, signer, 10*time.Minute,
		slog.New(slog.NewTextHandler(io.Discard, nil))).Routes(mux)
	ts := httptest.NewServer(mux)
	t.Cleanup(ts.Close)

	status, raw := post(t, ts, "m1", subtitleBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	got := decodeResponse(t, raw)
	if got.Subtitle == nil {
		t.Fatalf("subtitle = null, body = %s", raw)
	}
	token := strings.Split(got.URL, "/")[2]
	if !strings.HasPrefix(got.Subtitle.URL, "/video/"+token+"/") {
		t.Errorf("subtitle.url %q does not share the main url's token", got.Subtitle.URL)
	}

	// Mount the middleware the way the server does, so the path reaches it
	// without the /video prefix.
	served := http.StripPrefix("/video", signer.Middleware(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusOK)
	})))
	for _, u := range []string{got.URL, got.Subtitle.URL} {
		rec := httptest.NewRecorder()
		served.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, u, nil))
		if rec.Code != http.StatusOK {
			t.Errorf("GET %s through signedlink = %d, want 200", u, rec.Code)
		}
	}
}

// TestSubtitleFormats covers which chosen tracks get a source subtitle document.
func TestSubtitleFormats(t *testing.T) {
	tests := []struct {
		name      string
		container string
		track     *vodengine.Track // nil: no subtitle track in the file
		body      string
		wantCodec string // "" means null
	}{
		{"ass", "matroska", ptr(subtitleTrack("ass", "eng")), subtitleBody, "ass"},
		{"ssa", "matroska", ptr(subtitleTrack("ssa", "eng")), subtitleBody, "ssa"},
		{"ass in webm", "webm", ptr(subtitleTrack("ass", "eng")), subtitleBody, "ass"},
		{"webvtt", "matroska", ptr(subtitleTrack("webvtt", "eng")), subtitleBody, "webvtt"},
		{"srt", "matroska", ptr(subtitleTrack("srt", "eng")), subtitleBody, "srt"},
		{"ass without matroska", "mp4", ptr(subtitleTrack("ass", "eng")), subtitleBody, ""},
		{"no track chosen", "matroska", ptr(subtitleTrack("ass", "eng")), validBody, ""},
		{"no subtitle track", "matroska", nil, subtitleBody, ""},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			f := probedFile("f1", "", "a.mkv")
			if tc.track != nil {
				f.MediaInfo = subtitleMediaInfo(t, tc.container, *tc.track)
			} else {
				f.MediaInfo = mediaInfoWithoutSubtitles(t, tc.container)
			}
			ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{"m1": {f}}},
				fakeEngine{locate: func(id string, _ vodengine.Target) (string, error) {
					return "hlsfmp4/" + id + "/master-v1-a1-t1.m3u8", nil
				}}, nil)

			status, raw := post(t, ts, "m1", tc.body)
			if status != http.StatusOK {
				t.Fatalf("status = %d, body = %s", status, raw)
			}
			got := decodeResponse(t, raw)
			if tc.wantCodec == "" {
				if got.Subtitle != nil {
					t.Errorf("subtitle = %+v, want null", *got.Subtitle)
				}
				if !bytes.Contains(raw, []byte(`"subtitle":null`)) {
					t.Errorf("subtitle must encode as null, body = %s", raw)
				}
				return
			}
			if got.Subtitle == nil {
				t.Fatalf("subtitle = null, want codec %q, body = %s", tc.wantCodec, raw)
			}
			if got.Subtitle.Codec != tc.wantCodec {
				t.Errorf("subtitle.codec = %q, want %q", got.Subtitle.Codec, tc.wantCodec)
			}
			if tc.wantCodec == "srt" || tc.wantCodec == "webvtt" {
				if got.Subtitle.Format != "vtt" || !strings.HasSuffix(got.Subtitle.URL, "/dash/f1/sub-t1.vtt") {
					t.Errorf("subtitle = %+v, want a full WebVTT document", *got.Subtitle)
				}
			}
		})
	}
}

// TestSubtitleLanguageOmitted: a track with no language drops the key rather
// than sending an empty string.
func TestSubtitleLanguageOmitted(t *testing.T) {
	f := probedFile("f1", "", "a.mkv")
	f.MediaInfo = subtitleMediaInfo(t, "matroska", subtitleTrack("ass", ""))
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{"m1": {f}}},
		fakeEngine{locate: func(id string, _ vodengine.Target) (string, error) {
			return "hlsfmp4/" + id + "/master-v1-a1-t1.m3u8", nil
		}}, nil)

	// An "on" mode with no language list takes any subtitle track.
	status, raw := post(t, ts, "m1", `{
		"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]},
		"preferences": {"subtitle_mode": "on"}
	}`)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	var body struct {
		Subtitle map[string]json.RawMessage `json:"subtitle"`
	}
	if err := json.Unmarshal(raw, &body); err != nil {
		t.Fatal(err)
	}
	if body.Subtitle == nil {
		t.Fatalf("subtitle = null, body = %s", raw)
	}
	if _, ok := body.Subtitle["language"]; ok {
		t.Errorf("subtitle has a language key, want it omitted: %s", raw)
	}
	if _, ok := body.Subtitle["url"]; !ok {
		t.Errorf("subtitle has no url: %s", raw)
	}
}

func ptr[T any](v T) *T { return &v }

// engineWithTranscode is a fake engine that advertises both HLS transcodes on
// top of a remux matrix, like an ffmpeg-backed engine.
func engineWithTranscode(canServe func(*vodengine.MediaInfo, vodengine.Target) (vodengine.Verdict, error)) fakeEngine {
	return fakeEngine{
		caps: vodengine.Capabilities{
			Entries: []vodengine.CapabilityEntry{{
				Target: vodengine.Target{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerFMP4},
				Codec:  "h264",
				Mode:   vodengine.ModeRemux,
			}},
			Transcode: &vodengine.TranscodeCapabilities{
				Targets: []vodengine.Target{
					{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerFMP4},
					{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerMPEGTS},
				},
				VideoCodecs: []string{"h264"},
				AudioCodecs: []string{"aac"},
				MaxHeight:   2160,
			},
		},
		canServe: canServe,
	}
}

// modeAware answers remux and transcode targets with their own mode.
func modeAware(_ *vodengine.MediaInfo, target vodengine.Target) (vodengine.Verdict, error) {
	if target.Transcode != nil {
		return vodengine.Verdict{OK: true, Mode: vodengine.ModeTranscode}, nil
	}
	return vodengine.Verdict{OK: true, Mode: vodengine.ModeRemux}, nil
}

func TestInvalidQuality(t *testing.T) {
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, fakeEngine{}, nil)

	for _, quality := range []string{"auto", "4k", "1080P"} {
		t.Run(quality, func(t *testing.T) {
			body := fmt.Sprintf(`{"profile":{"protocols":["hls"],"packagers":["fmp4"]},"quality":%q}`, quality)
			status, raw := post(t, ts, "m1", body)
			if status != http.StatusBadRequest {
				t.Fatalf("status = %d, body = %s", status, raw)
			}
			if code := decodeError(t, raw).Error.Code; code != "invalid_quality" {
				t.Errorf("code = %q, want invalid_quality", code)
			}
		})
	}
}

func TestQualityPresetTranscodes(t *testing.T) {
	var spec *vodengine.TranscodeSpec
	engine := engineWithTranscode(modeAware)
	engine.locate = func(id string, target vodengine.Target) (string, error) {
		spec = target.Transcode
		return "hlsfmp4/" + id + "/master-qh720r4000.m3u8", nil
	}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, engine, nil)

	body := `{
		"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]},
		"quality": "720p"
	}`
	status, raw := post(t, ts, "m1", body)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	got := decodeResponse(t, raw)
	if got.Mode != vodengine.ModeTranscode {
		t.Errorf("mode = %q, want transcode", got.Mode)
	}
	if got.Processing != (trackProcessing{Video: vodengine.ModeTranscode, Audio: vodengine.ModeTranscode}) {
		t.Errorf("processing = %+v, want both transcoded", got.Processing)
	}
	if got.TranscodeReason != selection.TranscodeReasonQuality {
		t.Errorf("transcode_reason = %q, want quality", got.TranscodeReason)
	}
	if got.Packager != vodengine.PackagerFMP4 {
		t.Errorf("packager = %s, want fmp4", got.Packager)
	}
	if spec == nil {
		t.Fatal("Location got no transcode spec")
	}
	if spec.MaxHeight != 720 || spec.MaxBitrateBPS != 4_000_000 || spec.VideoCodec != "h264" {
		t.Errorf("spec = %#v, want h264/720p/4Mbps", *spec)
	}
	if want := "/video/" + testToken + "/hlsfmp4/f1/master-qh720r4000.m3u8"; got.URL != want {
		t.Errorf("url = %q, want %q", got.URL, want)
	}
}

func TestQualityRemuxImpossibleFallsBack(t *testing.T) {
	engine := engineWithTranscode(func(_ *vodengine.MediaInfo, target vodengine.Target) (vodengine.Verdict, error) {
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
	})
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, engine, nil)

	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	got := decodeResponse(t, raw)
	if got.Mode != vodengine.ModeTranscode {
		t.Errorf("mode = %q, want transcode", got.Mode)
	}
	if got.TranscodeReason != selection.TranscodeReasonCodecUnsupported {
		t.Errorf("transcode_reason = %q, want codec_unsupported", got.TranscodeReason)
	}
}

func TestQualityPresetWithoutTranscodeSection(t *testing.T) {
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, fakeEngine{}, nil)

	body := `{
		"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]},
		"quality": "1080p"
	}`
	status, raw := post(t, ts, "m1", body)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	got := decodeResponse(t, raw)
	if got.Mode != vodengine.ModeRemux {
		t.Errorf("mode = %q, want remux with transcoding disabled", got.Mode)
	}
	if got.TranscodeReason != "" {
		t.Errorf("transcode_reason = %q, want none", got.TranscodeReason)
	}
}

func TestQualityMPEGTSOnlyProfile(t *testing.T) {
	var packager vodengine.Packager
	engine := engineWithTranscode(modeAware)
	engine.locate = func(_ string, target vodengine.Target) (string, error) {
		packager = target.Packager
		return "hls/f1/master-qh720r4000.m3u8", nil
	}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, engine, nil)

	body := `{
		"profile": {"protocols": ["hls"], "packagers": ["mpegts"], "video_codecs": ["h264"], "audio_codecs": ["aac"]},
		"quality": "720p"
	}`
	status, raw := post(t, ts, "m1", body)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	got := decodeResponse(t, raw)
	if got.Mode != vodengine.ModeTranscode {
		t.Errorf("mode = %q, want transcode", got.Mode)
	}
	if got.Packager != vodengine.PackagerMPEGTS || packager != vodengine.PackagerMPEGTS {
		t.Errorf("packager = %s/location %s, want mpegts", got.Packager, packager)
	}
}

// burnBody starts playback with the given burn_subtitle, optionally at a
// quality preset.
func burnBody(burn int, quality string) string {
	qualityField := ""
	if quality != "" {
		qualityField = fmt.Sprintf(`"quality": %q,`, quality)
	}
	return fmt.Sprintf(`{
		"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]},
		%s
		"burn_subtitle": %d
	}`, qualityField, burn)
}

func TestBurnSubtitleTranscodes(t *testing.T) {
	f := probedFile("f1", "", "a.mkv")
	f.MediaInfo = subtitleMediaInfo(t, "matroska", subtitleTrack("pgs", "eng"))
	var spec *vodengine.TranscodeSpec
	engine := engineWithTranscode(func(_ *vodengine.MediaInfo, target vodengine.Target) (vodengine.Verdict, error) {
		if target.Transcode == nil {
			t.Error("burn-in tried a remux target")
		}
		spec = target.Transcode
		return vodengine.Verdict{OK: true, Mode: vodengine.ModeTranscode}, nil
	})
	engine.locate = func(id string, _ vodengine.Target) (string, error) {
		return "hlsfmp4/" + id + "/master-v1-a1-qh720r4000b1.m3u8", nil
	}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{"m1": {f}}}, engine, nil)

	status, raw := post(t, ts, "m1", burnBody(1, "720p"))
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	got := decodeResponse(t, raw)
	if got.Mode != vodengine.ModeTranscode {
		t.Errorf("mode = %q, want transcode", got.Mode)
	}
	if got.TranscodeReason != selection.TranscodeReasonBurnSubtitle {
		t.Errorf("transcode_reason = %q, want burn_subtitle", got.TranscodeReason)
	}
	if got.Tracks.Subtitle != 1 {
		t.Errorf("tracks.subtitle = %d, want the burned track 1", got.Tracks.Subtitle)
	}
	if got.Subtitle != nil {
		t.Errorf("subtitle = %+v, want null for a burned-in track", got.Subtitle)
	}
	if !bytes.Contains(raw, []byte(`"subtitle":null`)) {
		t.Errorf("subtitle must encode as null when burned in, body = %s", raw)
	}
	if got.Unavailable == nil || len(got.Unavailable) != 0 {
		t.Errorf("unavailable = %#v, want empty: the burned track is served", got.Unavailable)
	}
	if spec == nil {
		t.Fatal("Location got no transcode spec")
	}
	if spec.BurnSubtitle != 1 || spec.MaxHeight != 720 || spec.MaxBitrateBPS != 4_000_000 {
		t.Errorf("spec = %#v, want burn 1 at 720p", *spec)
	}
	if want := "/video/" + testToken + "/hlsfmp4/f1/master-v1-a1-qh720r4000b1.m3u8"; got.URL != want {
		t.Errorf("url = %q, want %q", got.URL, want)
	}
}

func TestBurnSubtitleInvalidTrack(t *testing.T) {
	f := probedFile("f1", "", "a.mkv")
	f.MediaInfo = subtitleMediaInfo(t, "matroska", subtitleTrack("pgs", "eng"))
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{"m1": {f}}},
		engineWithTranscode(modeAware), nil)

	for _, burn := range []int{0, 2} {
		t.Run(fmt.Sprint(burn), func(t *testing.T) {
			status, raw := post(t, ts, "m1", burnBody(burn, ""))
			if status != http.StatusBadRequest {
				t.Fatalf("status = %d, body = %s", status, raw)
			}
			if code := decodeError(t, raw).Error.Code; code != "invalid_subtitle" {
				t.Errorf("code = %q, want invalid_subtitle", code)
			}
		})
	}
}

func TestBurnSubtitleRefused(t *testing.T) {
	f := probedFile("f1", "", "a.mkv")
	f.MediaInfo = subtitleMediaInfo(t, "matroska", subtitleTrack("srt", "eng"))
	engine := engineWithTranscode(func(_ *vodengine.MediaInfo, target vodengine.Target) (vodengine.Verdict, error) {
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
	})
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{"m1": {f}}}, engine, nil)

	status, raw := post(t, ts, "m1", burnBody(1, ""))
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
	want := []selection.UnavailableTrack{{
		Type: "subtitle", Number: 1, Reason: string(vodengine.ReasonBurnInUnsupported),
	}}
	if len(details.Reasons) != 1 || details.Reasons[0] != want[0] {
		t.Fatalf("reasons = %#v, want %#v", details.Reasons, want)
	}
}

func TestBurnSubtitleTranscodingDisabled(t *testing.T) {
	f := probedFile("f1", "", "a.mkv")
	f.MediaInfo = subtitleMediaInfo(t, "matroska", subtitleTrack("pgs", "eng"))
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{"m1": {f}}}, fakeEngine{}, nil)

	status, raw := post(t, ts, "m1", burnBody(1, ""))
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
	want := []selection.UnavailableTrack{{
		Type: "subtitle", Number: 1, Reason: string(vodengine.ReasonTranscodeUnavailable),
	}}
	if len(details.Reasons) != 1 || details.Reasons[0] != want[0] {
		t.Fatalf("reasons = %#v, want %#v", details.Reasons, want)
	}
}

// TestBurnSubtitleNoASSDocument pins the response even for a burnable-looking
// ASS track: the engine would accept it in this fake, but a burned-in track has
// no .ass document regardless of its format.
func TestBurnSubtitleNoASSDocument(t *testing.T) {
	f := probedFile("f1", "", "a.mkv")
	f.MediaInfo = subtitleMediaInfo(t, "matroska", subtitleTrack("ass", "eng"))
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{"m1": {f}}},
		engineWithTranscode(modeAware), nil)

	status, raw := post(t, ts, "m1", burnBody(1, ""))
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	got := decodeResponse(t, raw)
	if got.Tracks.Subtitle != 1 {
		t.Errorf("tracks.subtitle = %d, want 1", got.Tracks.Subtitle)
	}
	if got.Subtitle != nil {
		t.Errorf("subtitle = %+v, want null for a burned-in track", got.Subtitle)
	}
}

// TestSubtitleURLOnTranscode pins the open question from the brief: vod serves
// sub-t<N>.ass from the item and prefix, not from the manifest name, so a
// transcoded stream keeps the same .ass URL next to its master.
func TestSubtitleURLOnTranscode(t *testing.T) {
	f := probedFile("f1", "", "a.mkv")
	f.MediaInfo = subtitleMediaInfo(t, "matroska", subtitleTrack("ass", "eng"))
	engine := engineWithTranscode(modeAware)
	engine.locate = func(id string, _ vodengine.Target) (string, error) {
		return "hlsfmp4/" + id + "/master-v1-a1-t1-qh720r4000.m3u8", nil
	}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{"m1": {f}}}, engine, nil)

	body := `{
		"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]},
		"preferences": {"subtitle_mode": "on", "subtitle_languages": ["eng"]},
		"quality": "720p"
	}`
	status, raw := post(t, ts, "m1", body)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	got := decodeResponse(t, raw)
	if got.Mode != vodengine.ModeTranscode {
		t.Fatalf("mode = %q, want transcode", got.Mode)
	}
	if got.Subtitle == nil {
		t.Fatalf("subtitle = null, want the ASS track on a transcode, body = %s", raw)
	}
	if want := "/video/" + testToken + "/hlsfmp4/f1/sub-t1.ass"; got.Subtitle.URL != want {
		t.Errorf("subtitle.url = %q, want %q", got.Subtitle.URL, want)
	}
}

const qualityBody = `{
	"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]},
	"quality": "720p"
}`

func TestAdmissionAdmitsUnderCap(t *testing.T) {
	admission := &fakeAdmission{}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, engineWithTranscode(modeAware), nil, WithAdmission(admission))

	status, raw := post(t, ts, "m1", qualityBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if got := decodeResponse(t, raw); got.Mode != vodengine.ModeTranscode {
		t.Errorf("mode = %q, want transcode", got.Mode)
	}
	if admission.calls != 1 {
		t.Errorf("Admit calls = %d, want 1", admission.calls)
	}
}

func TestAdmissionRefusesOverCap(t *testing.T) {
	admission := &fakeAdmission{admit: func(string, *vodengine.TranscodeSpec) (time.Duration, bool) {
		return 7 * time.Second, false
	}}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, engineWithTranscode(modeAware), nil, WithAdmission(admission))

	resp, raw := postFull(t, ts, "m1", qualityBody)
	if resp.StatusCode != http.StatusServiceUnavailable {
		t.Fatalf("status = %d, body = %s", resp.StatusCode, raw)
	}
	env := decodeError(t, raw)
	if env.Error.Code != "transcode_busy" {
		t.Errorf("code = %q, want transcode_busy", env.Error.Code)
	}
	if got := resp.Header.Get("Retry-After"); got != "7" {
		t.Errorf("Retry-After = %q, want 7", got)
	}
	var details struct {
		RetryAfterS int `json:"retry_after_s"`
	}
	if err := json.Unmarshal(env.Error.Details, &details); err != nil {
		t.Fatalf("decode details %q: %v", env.Error.Details, err)
	}
	if details.RetryAfterS != 7 {
		t.Errorf("details.retry_after_s = %d, want 7", details.RetryAfterS)
	}
}

func TestRemuxIsNeverRefused(t *testing.T) {
	admission := &fakeAdmission{admit: func(string, *vodengine.TranscodeSpec) (time.Duration, bool) {
		return time.Second, false
	}}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, engineWithTranscode(modeAware), nil, WithAdmission(admission))

	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if got := decodeResponse(t, raw); got.Mode != vodengine.ModeRemux {
		t.Errorf("mode = %q, want remux", got.Mode)
	}
	if admission.calls != 0 {
		t.Errorf("Admit calls = %d for a remux, want 0", admission.calls)
	}
}

// mediaInfoWithoutSubtitles is the probe of a file with no subtitle tracks.
func mediaInfoWithoutSubtitles(t *testing.T, container string) json.RawMessage {
	t.Helper()
	raw, err := json.Marshal(vodengine.MediaInfo{
		ID:        "f1",
		Container: container,
		Tracks: []vodengine.Track{
			{Index: 0, Number: 1, Type: vodengine.TrackVideo, Codec: "avc1.640028", CodecName: "h264",
				Video: &vodengine.VideoInfo{Width: 1920, Height: 1080}},
			{Index: 1, Number: 1, Type: vodengine.TrackAudio, Codec: "mp4a.40.2", CodecName: "aac",
				Default: true, Audio: &vodengine.AudioInfo{Channels: 2}},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	return raw
}

func TestTTLProviderAppliesToNewLinks(t *testing.T) {
	fixed := time.Date(2026, 1, 2, 3, 4, 5, 0, time.UTC)
	ttl := 10 * time.Minute
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, fakeEngine{}, nil,
		WithClock(func() time.Time { return fixed }),
		WithTTLProvider(func() time.Duration { return ttl }))

	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if got, want := decodeResponse(t, raw).ExpiresAt, fixed.Add(10*time.Minute).Format(time.RFC3339); got != want {
		t.Errorf("expires_at = %q, want %q", got, want)
	}

	ttl = time.Hour
	status, raw = post(t, ts, "m1", validBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if got, want := decodeResponse(t, raw).ExpiresAt, fixed.Add(time.Hour).Format(time.RFC3339); got != want {
		t.Errorf("expires_at after change = %q, want %q", got, want)
	}
}

func TestSessionOpenedForRemux(t *testing.T) {
	fixed := time.Date(2026, 1, 2, 3, 4, 5, 0, time.UTC)
	sessions := &fakeSessions{}
	var claims []string
	ts := newServerWith(t, fakeItems{
		files: map[string][]catalog.VideoFile{"m1": {probedFile("f1", "", "a.mp4")}},
		info:  map[string]ItemInfo{"m1": {Title: "Alien", Year: 1979}},
	}, fakeEngine{}, nil, recordingSigner{sessionIDs: &claims},
		WithClock(func() time.Time { return fixed }),
		WithSessions(sessions))

	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if len(sessions.opened) != 1 {
		t.Fatalf("opened %d sessions, want 1", len(sessions.opened))
	}
	got := sessions.opened[0]
	want := OpenedSession{
		UserID:    testUserID,
		Kind:      "movie",
		ItemID:    "m1",
		Item:      ItemInfo{Title: "Alien", Year: 1979},
		FileID:    "f1",
		Mode:      string(vodengine.ModeRemux),
		ExpiresAt: fixed.Add(10 * time.Minute),
		Protocol:  "hls",
		Packager:  "fmp4",
		Video:     &VideoFacts{Codec: "h264", Width: 1920, Height: 1080},
		Audio:     &AudioFacts{Codec: "aac", Channels: 2},
	}
	if !reflect.DeepEqual(got, want) {
		t.Errorf("opened = %+v\nwant %+v", got, want)
	}
	if len(claims) != 1 || claims[0] != "sess-1" {
		t.Errorf("link session claims = %q, want [sess-1]", claims)
	}
}

func TestSessionOpenedForTranscodeCarriesReason(t *testing.T) {
	sessions := &fakeSessions{}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, engineWithTranscode(modeAware), nil, WithSessions(sessions))

	status, raw := post(t, ts, "m1", qualityBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	resp := decodeResponse(t, raw)
	if len(sessions.opened) != 1 {
		t.Fatalf("opened %d sessions, want 1", len(sessions.opened))
	}
	got := sessions.opened[0]
	if got.Mode != string(vodengine.ModeTranscode) || got.Mode != string(resp.Mode) {
		t.Errorf("session mode = %q, response mode = %q, want transcode", got.Mode, resp.Mode)
	}
	if got.TranscodeReason == "" || got.TranscodeReason != string(resp.TranscodeReason) {
		t.Errorf("session reason = %q, response reason = %q", got.TranscodeReason, resp.TranscodeReason)
	}
}

// richMediaInfo is a 4K HEVC source with two audio tracks; the second is the
// one a language preference would pick, so the session must name it.
func richMediaInfo(t *testing.T) json.RawMessage {
	t.Helper()
	raw, err := json.Marshal(vodengine.MediaInfo{
		ID:         "f2",
		Container:  "mp4",
		DurationMS: 5400000,
		Tracks: []vodengine.Track{
			{Index: 0, Number: 1, Type: vodengine.TrackVideo, Codec: "hvc1.2.4.L150", CodecName: "hevc",
				Video: &vodengine.VideoInfo{Width: 3840, Height: 2160}},
			{Index: 1, Number: 1, Type: vodengine.TrackAudio, Codec: "mp4a.40.2", CodecName: "aac",
				Language: "fra", Default: true, Audio: &vodengine.AudioInfo{Channels: 2}},
			{Index: 2, Number: 2, Type: vodengine.TrackAudio, Codec: "ac-3", CodecName: "ac3",
				Language: "eng", Audio: &vodengine.AudioInfo{Channels: 6}},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	return raw
}

func TestSessionFactsForTranscode(t *testing.T) {
	sessions := &fakeSessions{}
	file := probedFile("f2", "", "a.mp4")
	file.MediaInfo = richMediaInfo(t)
	ts := newServer(t, fakeItems{
		files: map[string][]catalog.VideoFile{"m1": {file}},
	}, engineWithTranscode(modeAware), nil, WithSessions(sessions))

	body := `{
		"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]},
		"preferences": {"audio_languages": ["eng"]},
		"quality": "720p"
	}`
	status, raw := post(t, ts, "m1", body)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	got := sessions.opened[0]
	if got.Protocol != "hls" || got.Packager != "fmp4" || got.DurationMS != 5400000 {
		t.Errorf("protocol, packager, duration = %q, %q, %d", got.Protocol, got.Packager, got.DurationMS)
	}
	if want := (VideoFacts{Codec: "hevc", Width: 3840, Height: 2160}); got.Video == nil || *got.Video != want {
		t.Errorf("video = %+v, want %+v", got.Video, want)
	}
	if want := (AudioFacts{Codec: "ac3", Channels: 6, Language: "eng"}); got.Audio == nil || *got.Audio != want {
		t.Errorf("audio = %+v, want the chosen eng track %+v", got.Audio, want)
	}
	if got.Output == nil || got.Output.VideoCodec != "h264" || got.Output.MaxHeight != 720 {
		t.Errorf("output = %+v, want h264 capped at 720", got.Output)
	}
}

func TestOutputMaxHeightNeverAboveSource(t *testing.T) {
	src := &VideoFacts{Codec: "h264", Width: 1280, Height: 720}
	tests := []struct {
		name string
		spec *vodengine.TranscodeSpec
		want *OutputFacts
	}{
		{"no transcode", nil, nil},
		{"no cap keeps source height", &vodengine.TranscodeSpec{VideoCodec: "h264"},
			&OutputFacts{VideoCodec: "h264", MaxHeight: 720}},
		{"cap below source", &vodengine.TranscodeSpec{VideoCodec: "h264", MaxHeight: 480, MaxBitrateBPS: 1500000},
			&OutputFacts{VideoCodec: "h264", MaxHeight: 480, BitrateBPS: 1500000}},
		{"cap above source", &vodengine.TranscodeSpec{VideoCodec: "h264", MaxHeight: 1080},
			&OutputFacts{VideoCodec: "h264", MaxHeight: 720}},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			if got := outputFacts(tt.spec, src); !reflect.DeepEqual(got, tt.want) {
				t.Errorf("outputFacts = %+v, want %+v", got, tt.want)
			}
		})
	}
}

func TestSessionOpenedForEpisode(t *testing.T) {
	sessions := &fakeSessions{}
	ts := newServer(t, fakeItems{
		episodes: map[string][]catalog.VideoFile{"e1": {probedFile("f1", "", "s01e02.mp4")}},
		info: map[string]ItemInfo{"e1": {
			Title: "Pilot", SeriesTitle: "The Show", Season: 1, Episode: 2, Year: 2008,
		}},
	}, fakeEngine{}, nil, WithSessions(sessions))

	status, raw := post(t, ts, "e1", validBody)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if len(sessions.opened) != 1 {
		t.Fatalf("opened %d sessions, want 1", len(sessions.opened))
	}
	got := sessions.opened[0]
	if got.Kind != "episode" || got.ItemID != "e1" {
		t.Errorf("kind/item = %q/%q, want episode/e1", got.Kind, got.ItemID)
	}
	want := ItemInfo{Title: "Pilot", SeriesTitle: "The Show", Season: 1, Episode: 2, Year: 2008}
	if got.Item != want {
		t.Errorf("item = %+v, want %+v", got.Item, want)
	}
}

func TestRefusedStartOpensNoSession(t *testing.T) {
	sessions := &fakeSessions{}
	admission := &fakeAdmission{admit: func(string, *vodengine.TranscodeSpec) (time.Duration, bool) {
		return time.Second, false
	}}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, engineWithTranscode(modeAware), nil, WithAdmission(admission), WithSessions(sessions))

	status, raw := post(t, ts, "m1", qualityBody)
	if status != http.StatusServiceUnavailable {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if len(sessions.opened) != 0 {
		t.Errorf("refused start opened %d sessions, want 0", len(sessions.opened))
	}
}

func TestSessionOpenFailureIsServerError(t *testing.T) {
	sessions := &fakeSessions{err: errors.New("no randomness")}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{
		"m1": {probedFile("f1", "", "a.mp4")},
	}}, fakeEngine{}, nil, WithSessions(sessions))

	status, raw := post(t, ts, "m1", validBody)
	if status != http.StatusInternalServerError {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
}

// clientNameBody starts playback with the given client_name, JSON-quoted so
// that any text, including spaces and non-ASCII, is sent as the client sent it.
func clientNameBody(t *testing.T, name string) string {
	t.Helper()
	quoted, err := json.Marshal(name)
	if err != nil {
		t.Fatal(err)
	}
	return `{"client_name":` + string(quoted) + `,` + validBody[1:]
}

func TestClientNameTrimmedIntoSession(t *testing.T) {
	sessions := &fakeSessions{}
	ts := newServer(t, fakeItems{
		files: map[string][]catalog.VideoFile{"m1": {probedFile("f1", "", "a.mp4")}},
	}, fakeEngine{}, nil, WithSessions(sessions))

	status, raw := post(t, ts, "m1", clientNameBody(t, "  Living room TV \t"))
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if len(sessions.opened) != 1 {
		t.Fatalf("opened %d sessions, want 1", len(sessions.opened))
	}
	if got := sessions.opened[0].ClientName; got != "Living room TV" {
		t.Errorf("ClientName = %q, want %q", got, "Living room TV")
	}
}

func TestClientNameBlankIsAbsent(t *testing.T) {
	for _, body := range []string{validBody, clientNameBody(t, ""), clientNameBody(t, " \t ")} {
		sessions := &fakeSessions{}
		ts := newServer(t, fakeItems{
			files: map[string][]catalog.VideoFile{"m1": {probedFile("f1", "", "a.mp4")}},
		}, fakeEngine{}, nil, WithSessions(sessions))

		status, raw := post(t, ts, "m1", body)
		if status != http.StatusOK {
			t.Fatalf("status = %d, body = %s", status, raw)
		}
		if len(sessions.opened) != 1 {
			t.Fatalf("opened %d sessions, want 1", len(sessions.opened))
		}
		if got := sessions.opened[0].ClientName; got != "" {
			t.Errorf("ClientName = %q, want empty", got)
		}
	}
}

func TestClientNameLengthIsCountedInRunes(t *testing.T) {
	ts := newServer(t, fakeItems{
		files: map[string][]catalog.VideoFile{"m1": {probedFile("f1", "", "a.mp4")}},
	}, fakeEngine{}, nil)

	// A name of 64 runes is accepted even though its bytes are more than 64.
	accepted := strings.Repeat("é", maxClientName)
	if status, raw := post(t, ts, "m1", clientNameBody(t, accepted)); status != http.StatusOK {
		t.Fatalf("64 runes: status = %d, body = %s", status, raw)
	}
	// Whitespace around the name does not count against the limit.
	padded := "  " + strings.Repeat("x", maxClientName) + "  "
	if status, raw := post(t, ts, "m1", clientNameBody(t, padded)); status != http.StatusOK {
		t.Fatalf("padded 64: status = %d, body = %s", status, raw)
	}
}

func TestClientNameTooLong(t *testing.T) {
	sessions := &fakeSessions{}
	ts := newServer(t, fakeItems{
		files: map[string][]catalog.VideoFile{"m1": {probedFile("f1", "", "a.mp4")}},
	}, fakeEngine{}, nil, WithSessions(sessions))

	status, raw := post(t, ts, "m1", clientNameBody(t, strings.Repeat("x", maxClientName+1)))
	if status != http.StatusBadRequest {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	if code := decodeError(t, raw).Error.Code; code != "invalid_client_name" {
		t.Errorf("code = %q, want invalid_client_name", code)
	}
	if len(sessions.opened) != 0 {
		t.Errorf("a refused start opened %d sessions", len(sessions.opened))
	}
}
