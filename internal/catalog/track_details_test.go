package catalog

import (
	"context"
	"testing"
)

// The stream details survive a save and a read, and a track saved without them
// reads back empty, as a file probed before the columns existed does.
func TestTrackDetailsRoundTrip(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)
	m := mustMovie(t, s, lib, "Arrival", 2016)

	f := mustFile(t, s, lib, m, "Arrival.mkv", []Track{
		{Type: "video", Number: 1, Codec: "hevc", Width: 3840, Height: 2160, Default: true, HDRFormat: "dolby_vision"},
		{Type: "audio", Number: 1, Codec: "truehd", Channels: 8, Default: true, Profile: "truehd"},
		{Type: "audio", Number: 2, Codec: "aac", Channels: 2},
	})

	tracks, err := s.ListTracks(ctx, f.ID)
	if err != nil || len(tracks) != 3 {
		t.Fatalf("ListTracks = %v, %v", tracks, err)
	}
	// ListTracks orders by type, so the audio tracks come before the video.
	truehd, aac, video := tracks[0], tracks[1], tracks[2]
	if video.HDRFormat != "dolby_vision" || video.Profile != "" {
		t.Errorf("video = %+v, want dolby_vision and no profile", video)
	}
	if truehd.Profile != "truehd" || truehd.HDRFormat != "" {
		t.Errorf("truehd = %+v, want profile truehd", truehd)
	}
	if aac.HDRFormat != "" || aac.Profile != "" {
		t.Errorf("aac = %+v, want both empty", aac)
	}
}
