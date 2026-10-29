package streams

import (
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/api"
)

var now = time.Date(2026, 10, 29, 12, 0, 0, 0, time.UTC)

// fakeSource returns a fixed list of sessions.
type fakeSource []Session

func (f fakeSource) Sessions(time.Time) []Session { return f }

func session(id, mode string) Session {
	return Session{
		ID:         id,
		User:       User{ID: "local", Name: "local"},
		Item:       Item{ID: "m-" + id, Kind: "movie", Title: "Alien"},
		StartedAt:  now,
		LastSeenAt: now,
		Mode:       mode,
	}
}

func TestBodyCountsAndItems(t *testing.T) {
	idle := session("c", "transcode")
	idle.Idle = true
	idle.TranscodeReason = "quality"
	src := fakeSource{session("a", "remux"), session("b", "transcode"), idle}

	body := New(src, nil).Body(now)
	if body.Active != 3 || body.Transcodes != 2 {
		t.Errorf("active/transcodes = %d/%d, want 3/2", body.Active, body.Transcodes)
	}
	if len(body.Items) != 3 || body.Items[0].ID != "a" {
		t.Fatalf("items = %+v, want the three sessions in source order", body.Items)
	}
	if !body.Items[2].Idle || body.Items[2].TranscodeReason != "quality" {
		t.Errorf("idle transcode item lost its flags: %+v", body.Items[2])
	}
}

func TestBodyCapsItemsButCountsAll(t *testing.T) {
	var src fakeSource
	for i := 0; i < maxItems+7; i++ {
		src = append(src, session(fmt.Sprint(i), "transcode"))
	}
	body := New(src, nil).Body(now)
	if body.Active != maxItems+7 || body.Transcodes != maxItems+7 {
		t.Errorf("active/transcodes = %d/%d, want %d", body.Active, body.Transcodes, maxItems+7)
	}
	if len(body.Items) != maxItems {
		t.Errorf("items = %d, want %d", len(body.Items), maxItems)
	}
}

func TestBodyEmptyIsNotNil(t *testing.T) {
	body := New(fakeSource(nil), nil).Body(now)
	if body.Items == nil || len(body.Items) != 0 || body.Active != 0 {
		t.Errorf("empty body = %+v, want no items and a non-nil slice", body)
	}
}

func TestEndpointJSON(t *testing.T) {
	season, episode, year := 1, 0, 2008
	ep := Session{
		ID:              "ep",
		User:            User{ID: "local", Name: "local"},
		Item:            Item{ID: "e1", Kind: "episode", Title: "Pilot", SeriesTitle: "The Show", Season: &season, Episode: &episode, Year: &year},
		StartedAt:       now,
		LastSeenAt:      now,
		Idle:            true,
		Mode:            "transcode",
		TranscodeReason: "burn_subtitle",
	}
	mux := api.NewMux()
	New(fakeSource{ep}, nil).Routes(mux)
	srv := httptest.NewServer(mux)
	defer srv.Close()

	resp, err := http.Get(srv.URL + "/api/v1/admin/streams")
	if err != nil {
		t.Fatalf("GET: %v", err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("status = %d", resp.StatusCode)
	}

	var got struct {
		Active     int `json:"active"`
		Transcodes int `json:"transcodes"`
		Items      []struct {
			ID   string `json:"id"`
			Item struct {
				Kind        string `json:"kind"`
				SeriesTitle string `json:"series_title"`
				Season      *int   `json:"season"`
				Episode     *int   `json:"episode"`
				Year        *int   `json:"year"`
			} `json:"item"`
			Idle            bool   `json:"idle"`
			Mode            string `json:"mode"`
			TranscodeReason string `json:"transcode_reason"`
		} `json:"items"`
	}
	if err := json.NewDecoder(resp.Body).Decode(&got); err != nil {
		t.Fatalf("decode: %v", err)
	}
	if got.Active != 1 || got.Transcodes != 1 || len(got.Items) != 1 {
		t.Fatalf("body = %+v", got)
	}
	item := got.Items[0]
	if item.Item.Kind != "episode" || item.Item.SeriesTitle != "The Show" || !item.Idle {
		t.Errorf("item = %+v", item)
	}
	if item.Item.Season == nil || *item.Item.Season != 1 || item.Item.Episode == nil || *item.Item.Episode != 0 {
		t.Errorf("season/episode 1/0 must be sent even when zero: %+v", item.Item)
	}
	if item.TranscodeReason != "burn_subtitle" || item.Mode != "transcode" {
		t.Errorf("mode/reason = %q/%q", item.Mode, item.TranscodeReason)
	}
}

func TestEndpointOmitsUnknownFields(t *testing.T) {
	mux := api.NewMux()
	New(fakeSource{session("a", "remux")}, nil).Routes(mux)
	srv := httptest.NewServer(mux)
	defer srv.Close()

	resp, err := http.Get(srv.URL + "/api/v1/admin/streams")
	if err != nil {
		t.Fatalf("GET: %v", err)
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatalf("read: %v", err)
	}
	raw := string(body)
	for _, key := range []string{`"season"`, `"episode"`, `"year"`, `"transcode_reason"`, `"series_title"`} {
		if strings.Contains(raw, key) {
			t.Errorf("movie without %s still sends it: %s", key, raw)
		}
	}
	if strings.Contains(raw, `"address"`) {
		t.Error("streams must not carry a client address")
	}
}

func TestEmptyEndpointListsNothing(t *testing.T) {
	mux := api.NewMux()
	New(fakeSource(nil), nil).Routes(mux)
	srv := httptest.NewServer(mux)
	defer srv.Close()

	resp, err := http.Get(srv.URL + "/api/v1/admin/streams")
	if err != nil {
		t.Fatalf("GET: %v", err)
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatalf("read: %v", err)
	}
	raw := string(body)
	if !strings.Contains(raw, `"items":[]`) {
		t.Errorf("empty items must be [], got %s", raw)
	}
}

// fakePositions answers every lookup with one saved position.
type fakePositions struct {
	ms      int64
	updated time.Time
	ok      bool
}

func (f fakePositions) Position(string, string, string) (int64, time.Time, bool) {
	return f.ms, f.updated, f.ok
}

func TestPositionOnlyWhenSavedAfterStart(t *testing.T) {
	tests := []struct {
		name      string
		positions fakePositions
		want      *int64
	}{
		{"no saved position", fakePositions{}, nil},
		{"saved before the session started", fakePositions{ms: 90000, updated: now.Add(-time.Second), ok: true}, nil},
		{"saved at the start instant", fakePositions{ms: 90000, updated: now, ok: true}, nil},
		{"saved after the session started", fakePositions{ms: 90000, updated: now.Add(time.Second), ok: true}, ptr(int64(90000))},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			body := New(fakeSource{session("a", "remux")}, nil, WithPositions(tt.positions)).Body(now)
			got := body.Items[0].PositionMS
			if (got == nil) != (tt.want == nil) || (got != nil && *got != *tt.want) {
				t.Errorf("PositionMS = %v, want %v", got, tt.want)
			}
		})
	}
}

func TestStreamFactsJSON(t *testing.T) {
	bare := session("a", "remux")
	full := session("b", "transcode")
	full.Protocol, full.Packager, full.DurationMS = "hls", "fmp4", 5400000
	full.Video = &Video{Codec: "hevc", Width: 3840, Height: 2160}
	full.Audio = &Audio{Codec: "ac3", Channels: 6, Language: "eng"}
	full.Output = &Output{VideoCodec: "h264", MaxHeight: 720, BitrateBPS: 4000000}
	full.BitrateBPS = ptr(int64(3500000))

	mux := api.NewMux()
	New(fakeSource{bare, full}, nil).Routes(mux)
	srv := httptest.NewServer(mux)
	defer srv.Close()

	resp, err := http.Get(srv.URL + "/api/v1/admin/streams")
	if err != nil {
		t.Fatalf("GET: %v", err)
	}
	defer resp.Body.Close()
	var got struct {
		Items []map[string]any `json:"items"`
	}
	if err := json.NewDecoder(resp.Body).Decode(&got); err != nil {
		t.Fatalf("decode: %v", err)
	}
	for _, key := range []string{"protocol", "packager", "duration_ms", "video", "audio", "output", "position_ms", "bitrate_bps"} {
		if _, ok := got.Items[0][key]; ok {
			t.Errorf("bare session sends %s", key)
		}
	}
	if got.Items[1]["protocol"] != "hls" || got.Items[1]["bitrate_bps"] != 3500000.0 {
		t.Errorf("full session = %v", got.Items[1])
	}
	if video, _ := got.Items[1]["video"].(map[string]any); video["width"] != 3840.0 {
		t.Errorf("video = %v", video)
	}
	if output, _ := got.Items[1]["output"].(map[string]any); output["max_height"] != 720.0 {
		t.Errorf("output = %v", output)
	}
}

func TestBitrateZeroIsSentWhenActive(t *testing.T) {
	s := session("a", "remux")
	s.BitrateBPS = ptr(int64(0))
	raw, err := json.Marshal(s)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(raw), `"bitrate_bps":0`) {
		t.Errorf("active session with no recent bytes must send bitrate_bps 0: %s", raw)
	}
}

func ptr[T any](v T) *T { return &v }

func TestClientOmittedWhenAbsent(t *testing.T) {
	named := session("a", "remux")
	named.Client = &Client{Name: "Living room TV"}
	bare := session("b", "remux")

	mux := api.NewMux()
	New(fakeSource{named, bare}, nil).Routes(mux)
	srv := httptest.NewServer(mux)
	defer srv.Close()

	resp, err := http.Get(srv.URL + "/api/v1/admin/streams")
	if err != nil {
		t.Fatalf("GET: %v", err)
	}
	defer resp.Body.Close()
	var got struct {
		Items []map[string]any `json:"items"`
	}
	if err := json.NewDecoder(resp.Body).Decode(&got); err != nil {
		t.Fatalf("decode: %v", err)
	}
	if _, ok := got.Items[1]["client"]; ok {
		t.Errorf("session without a client sends client: %v", got.Items[1]["client"])
	}
	client, _ := got.Items[0]["client"].(map[string]any)
	if len(client) != 1 || client["name"] != "Living room TV" {
		t.Errorf("client = %v, want only name", client)
	}
}
