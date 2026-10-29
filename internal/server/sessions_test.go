package server

import (
	"testing"
	"time"

	"github.com/kownip/moss/internal/playback/sessions"
	"github.com/kownip/moss/internal/playback/start"
)

func TestStreamSessionMapsFacts(t *testing.T) {
	bps := int64(3500000)
	v := sessions.View{
		Session: sessions.Session{
			ID:         "s1",
			Item:       sessions.Item{ID: "e1", Kind: "episode", Season: 0, Episode: 2},
			StartedAt:  time.Unix(1, 0),
			Mode:       "transcode",
			Protocol:   "hls",
			Packager:   "mpegts",
			DurationMS: 2640000,
			Video:      &sessions.Video{Codec: "hevc", Width: 3840, Height: 2160},
			Audio:      &sessions.Audio{Codec: "ac3", Channels: 6, Language: "eng"},
			Output:     &sessions.Output{VideoCodec: "h264", MaxHeight: 720, BitrateBPS: 4000000},
		},
		BitrateBPS: &bps,
	}
	got := streamSession(v)
	if got.Protocol != "hls" || got.Packager != "mpegts" || got.DurationMS != 2640000 {
		t.Errorf("protocol, packager, duration = %q, %q, %d", got.Protocol, got.Packager, got.DurationMS)
	}
	if got.Video == nil || got.Video.Width != 3840 || got.Audio == nil || got.Audio.Language != "eng" ||
		got.Output == nil || got.Output.MaxHeight != 720 {
		t.Errorf("streams = %+v %+v %+v", got.Video, got.Audio, got.Output)
	}
	if got.BitrateBPS == nil || *got.BitrateBPS != bps {
		t.Errorf("BitrateBPS = %v, want %d", got.BitrateBPS, bps)
	}
	if got.Item.Season == nil || *got.Item.Season != 0 {
		t.Errorf("episode season 0 must be sent, got %v", got.Item.Season)
	}
}

func TestStartFactsReachTheRegistry(t *testing.T) {
	reg := sessions.New(time.Minute, time.Hour)
	now := time.Unix(100, 0)
	_, err := startSessions{reg}.Open(start.OpenedSession{
		UserID:     "local",
		Kind:       "movie",
		ItemID:     "m1",
		Mode:       "transcode",
		ExpiresAt:  now.Add(time.Hour),
		Protocol:   "dash",
		Packager:   "fmp4",
		DurationMS: 1000,
		Video:      &start.VideoFacts{Codec: "h264", Width: 1280, Height: 720},
		Audio:      &start.AudioFacts{Codec: "aac", Channels: 2},
		Output:     &start.OutputFacts{VideoCodec: "h264", MaxHeight: 480},
	}, now)
	if err != nil {
		t.Fatalf("Open: %v", err)
	}
	got := sessionViews{reg: reg, names: func(string) (string, bool) { return "", false }}.Sessions(now)
	if len(got) != 1 || got[0].Protocol != "dash" || got[0].Packager != "fmp4" || got[0].DurationMS != 1000 {
		t.Fatalf("sessions = %+v", got)
	}
	if got[0].Video.Height != 720 || got[0].Audio.Channels != 2 || got[0].Output.MaxHeight != 480 {
		t.Errorf("facts lost in the registry: %+v %+v %+v", got[0].Video, got[0].Audio, got[0].Output)
	}
	if got[0].Output.BitrateBPS != 0 {
		t.Errorf("unknown bitrate cap must stay 0, got %d", got[0].Output.BitrateBPS)
	}
}

// TestClientNameFlowsToStreamItem follows a start's client name from the
// opened session, through the registry, to the streams item. A blank name
// leaves the item without a client.
func TestClientNameFlowsToStreamItem(t *testing.T) {
	reg := sessions.New(time.Minute, time.Hour)
	now := time.Unix(100, 0)
	for _, name := range []string{"Living room TV", ""} {
		_, err := startSessions{reg}.Open(start.OpenedSession{
			UserID:     "local",
			Kind:       "movie",
			ItemID:     "m1",
			Mode:       "remux",
			ExpiresAt:  now.Add(time.Hour),
			ClientName: name,
		}, now)
		if err != nil {
			t.Fatalf("Open: %v", err)
		}
	}
	got := sessionViews{reg: reg, names: func(string) (string, bool) { return "", false }}.Sessions(now)
	if len(got) != 2 {
		t.Fatalf("sessions = %d, want 2", len(got))
	}
	named, bare := 0, 0
	for _, s := range got {
		if s.Client == nil {
			bare++
			continue
		}
		named++
		if s.Client.Name != "Living room TV" {
			t.Errorf("client name = %q, want Living room TV", s.Client.Name)
		}
	}
	if named != 1 || bare != 1 {
		t.Errorf("named, bare = %d, %d; want 1, 1", named, bare)
	}
}
