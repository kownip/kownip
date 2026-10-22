// Location is a pure string builder (stage 5b): the track selection travels
// in the URL, so a signed link and the manifest it names agree without state.
package vod

import (
	"errors"
	"strings"
	"testing"
)

func TestLocation(t *testing.T) {
	hlsFMP4 := Target{Protocol: ProtocolHLS, Packager: PackagerFMP4}
	hlsTS := Target{Protocol: ProtocolHLS, Packager: PackagerMPEGTS}
	dashFMP4 := Target{Protocol: ProtocolDASH, Packager: PackagerFMP4}
	dashWebM := Target{Protocol: ProtocolDASH, Packager: PackagerWebM}

	cases := []struct {
		name   string
		id     string
		target Target
		want   string
	}{
		{"hls fmp4", "9f3a", hlsFMP4, "hlsfmp4/9f3a/master.m3u8"},
		{"hls mpegts", "9f3a", hlsTS, "hls/9f3a/master.m3u8"},
		{"dash fmp4", "9f3a", dashFMP4, "dash/9f3a/manifest.mpd"},
		{"dash webm", "9f3a", dashWebM, "dash/9f3a/manifest.mpd"},
		{
			"only selected video and audio", "9f3a",
			Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Video: 1, Audio: 2, OnlySelected: true},
			"hlsfmp4/9f3a/master-v1-a2.m3u8",
		},
		{
			"only selected audio (video zero omits the token)", "9f3a",
			Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Audio: 2, OnlySelected: true},
			"hlsfmp4/9f3a/master-a2.m3u8",
		},
		{
			"only selected video (audio zero omits the token)", "9f3a",
			Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Video: 1, OnlySelected: true},
			"hlsfmp4/9f3a/master-v1.m3u8",
		},
		{
			"only selected, all zero", "9f3a",
			Target{Protocol: ProtocolDASH, Packager: PackagerFMP4, OnlySelected: true},
			"dash/9f3a/manifest.mpd",
		},
		{
			"default audio token", "9f3a",
			Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Audio: 2},
			"hlsfmp4/9f3a/master-da2.m3u8",
		},
		{
			"default audio with video", "9f3a",
			Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Video: 1, Audio: 2},
			"hlsfmp4/9f3a/master-v1-da2.m3u8",
		},
		{
			"dash default audio", "9f3a",
			Target{Protocol: ProtocolDASH, Packager: PackagerFMP4, Audio: 2},
			"dash/9f3a/manifest-da2.mpd",
		},
		{
			"only selected subtitle", "9f3a",
			Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Video: 1, Audio: 2, Subtitle: 3, OnlySelected: true},
			"hlsfmp4/9f3a/master-v1-a2-t3.m3u8",
		},
		{
			"only selected subtitle without a/v", "9f3a",
			Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Subtitle: 2, OnlySelected: true},
			"hlsfmp4/9f3a/master-t2.m3u8",
		},
		{
			"default subtitle token", "9f3a",
			Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Subtitle: 2},
			"hlsfmp4/9f3a/master-dt2.m3u8",
		},
		{
			"default subtitle with video", "9f3a",
			Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Video: 1, Subtitle: 2},
			"hlsfmp4/9f3a/master-v1-dt2.m3u8",
		},
		{
			"dash default subtitle", "9f3a",
			Target{Protocol: ProtocolDASH, Packager: PackagerFMP4, Subtitle: 2},
			"dash/9f3a/manifest-dt2.mpd",
		},
		{
			"dash only selected subtitle", "9f3a",
			Target{Protocol: ProtocolDASH, Packager: PackagerFMP4, Subtitle: 2, OnlySelected: true},
			"dash/9f3a/manifest-t2.mpd",
		},
		{
			"escaped id", "a/b c",
			hlsFMP4,
			"hlsfmp4/a%2Fb%20c/master.m3u8",
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got, err := Location(tc.id, tc.target)
			if err != nil {
				t.Fatalf("Location: %v", err)
			}
			if got != tc.want {
				t.Errorf("Location = %q, want %q", got, tc.want)
			}
			if strings.HasPrefix(got, "/") {
				t.Errorf("Location must be relative without a leading slash: %q", got)
			}
		})
	}
}

func TestLocationErrors(t *testing.T) {
	valid := Target{Protocol: ProtocolHLS, Packager: PackagerFMP4}

	for _, tc := range []struct {
		name   string
		id     string
		target Target
	}{
		{"hls webm has no muxer", "id", Target{Protocol: ProtocolHLS, Packager: PackagerWebM}},
		{"dash mpegts has no muxer", "id", Target{Protocol: ProtocolDASH, Packager: PackagerMPEGTS}},
		{"unknown protocol", "id", Target{Protocol: "auto", Packager: PackagerFMP4}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			_, err := Location(tc.id, tc.target)
			if !errors.Is(err, ErrUnsupportedFormat) {
				t.Fatalf("Location error = %v, want ErrUnsupportedFormat", err)
			}
		})
	}

	for _, tc := range []struct {
		name   string
		target Target
	}{
		{"negative video", Target{Protocol: valid.Protocol, Packager: valid.Packager, Video: -1}},
		{"negative audio", Target{Protocol: valid.Protocol, Packager: valid.Packager, Audio: -1}},
		{"negative subtitle", Target{Protocol: valid.Protocol, Packager: valid.Packager, Subtitle: -1}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			_, err := Location("id", tc.target)
			if err == nil {
				t.Fatal("Location accepted a negative track number")
			}
			if errors.Is(err, ErrUnsupportedFormat) {
				t.Fatalf("negative number reported as an unsupported format: %v", err)
			}
			if !strings.Contains(err.Error(), "negative") {
				t.Errorf("error does not mention the negative number: %v", err)
			}
		})
	}

	// Subtitle zero is simply "none".
	if _, err := Location("id", Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Subtitle: 0}); err != nil {
		t.Errorf("Subtitle 0 must be ignored: %v", err)
	}
}
