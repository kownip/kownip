// Router table for the -qa audio transcode token (backlog B7).
package httpx

import (
	"errors"
	"net/http"
	"testing"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/transcode/spec"
	"github.com/kownip/vod/internal/verr"
)

func TestParseAudioTranscodeRoutes(t *testing.T) {
	want := spec.AudioSpec{Codec: "aac", Channels: 6, BitrateBPS: 384_000}
	cases := []struct {
		name    string
		uri     string
		kind    Kind
		segment uint32
	}{
		{"master", "/hlsfmp4/9f3a/master-v1-a2-t1-qaac6r384.m3u8", KindHLSMaster, 0},
		{"audio playlist", "/hlsfmp4/9f3a/index-a2-qaac6r384.m3u8", KindHLSIndex, 0},
		{"audio segment", "/hlsfmp4/9f3a/seg-3-a2-qaac6r384.m4s", KindHLSFMP4, 2},
		{"audio init", "/hlsfmp4/9f3a/init-a2-qaac6r384.mp4", KindHLSInit, 0},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			route, err := ParseRoute(c.uri)
			if err != nil {
				t.Fatalf("ParseRoute(%q): %v", c.uri, err)
			}
			if route.Kind != c.kind || route.SegmentIndex != c.segment {
				t.Errorf("kind = %v segment = %d, want %v %d", route.Kind, route.SegmentIndex, c.kind, c.segment)
			}
			if route.AudioTranscode == nil || *route.AudioTranscode != want {
				t.Errorf("AudioTranscode = %+v, want %+v", route.AudioTranscode, want)
			}
			if route.Transcode != nil {
				t.Errorf("Transcode = %+v, want nil", route.Transcode)
			}
		})
	}

	// The tracks the request names stay selected; -qa clears nothing.
	route, err := ParseRoute("/hlsfmp4/9f3a/master-v1-a2-qaac6r384.m3u8")
	if err != nil {
		t.Fatal(err)
	}
	if !media.TrackMaskIsBitSet(&route.TracksMask[media.MediaTypeAudio], 1) ||
		!media.TrackMaskIsBitSet(&route.TracksMask[media.MediaTypeVideo], 0) {
		t.Errorf("masks do not select v1 and a2: %+v", route.TracksMask)
	}

	// The video's own playlist in the same master has no token.
	plain, err := ParseRoute("/hlsfmp4/9f3a/index-v1.m3u8")
	if err != nil || plain.AudioTranscode != nil {
		t.Errorf("plain index: err = %v, AudioTranscode = %+v", err, plain.AudioTranscode)
	}
}

func TestParseAudioTranscodeBadTokens(t *testing.T) {
	for _, uri := range []string{
		"/hlsfmp4/9f3a/master-v1-a2-qaac06r384.m3u8", // leading zero
		"/hlsfmp4/9f3a/master-v1-a2-qaac7r384.m3u8",  // 7 channels
		"/hlsfmp4/9f3a/master-v1-a2-qaxc6r384.m3u8",  // unknown codec
		"/hlsfmp4/9f3a/master-v1-a2-qaac6r31.m3u8",   // below 32 kbps
		"/hlsfmp4/9f3a/master-v1-a2-qaac6.m3u8",      // missing bitrate
		"/hlsfmp4/9f3a/master-qaac6r384-v1-a2.m3u8",  // the token must follow the tracks
	} {
		t.Run(uri, func(t *testing.T) { mustStatus(t, uri, http.StatusBadRequest) })
	}
}

func TestParseAudioTranscodeUnsupportedFormat(t *testing.T) {
	for _, uri := range []string{
		"/hls/9f3a/master-v1-a2-qaac6r384.m3u8",   // MPEG-TS location
		"/hls/9f3a/seg-1-a2-qaac6r384.m4s",        // MPEG-TS location
		"/dash/9f3a/manifest-v1-a2-qaac6r384.mpd", // DASH
		"/hlsfmp4/9f3a/iframes-v1-qaac6r384.m3u8", // no iframe playlist
		"/hlsfmp4/9f3a/seg-1-a2-t1-qaac6r384.vtt", // subtitles carry no token
	} {
		t.Run(uri, func(t *testing.T) {
			_, err := ParseRoute(uri)
			if err == nil {
				t.Fatalf("ParseRoute(%q) succeeded", uri)
			}
			if StatusCode(err) != http.StatusNotFound || !errors.Is(err, verr.ErrUnsupportedFormat) {
				t.Errorf("ParseRoute(%q) = %v (status %d), want a 404 wrapping ErrUnsupportedFormat", uri, err, StatusCode(err))
			}
		})
	}
}
