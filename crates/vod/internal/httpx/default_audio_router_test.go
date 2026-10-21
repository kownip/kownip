// The -da<N> token (stage 5b): "default audio N" combines with the existing
// v/a track tokens in any order. On its own it must NOT clear the track masks
// the descriptor set up (master/manifest select every track); that is what
// makes `master-da2.m3u8` list all tracks with a2 as the default.
package httpx

import (
	"testing"

	"github.com/kownip/vod/internal/media"
)

func TestParseDefaultAudioToken(t *testing.T) {
	r := mustRoute(t, "/hls/avc_aac_2audio.mp4/master-da2.m3u8")
	if r.Kind != KindHLSMaster {
		t.Fatalf("kind = %v", r.Kind)
	}
	if r.DefaultAudio != 2 {
		t.Fatalf("DefaultAudio = %d, want 2", r.DefaultAudio)
	}
	// A da-only token must keep the master's multi-stream defaults: every
	// bit of every type set, exactly like master.m3u8.
	for mt := 0; mt < int(media.MediaTypeCount); mt++ {
		if r.TracksMask[mt][0] != ^uint64(0) {
			t.Fatalf("da-only must keep all mask bits for type %d: %+v", mt, r.TracksMask)
		}
	}

	// Order-insensitive and combinable with v/a tokens. As with any v/a run,
	// the first tracked token clears the descriptor's masks: v1 alone leaves
	// the audio mask empty.
	for _, uri := range []string{
		"/hls/avc_aac_2audio.mp4/master-da2-v1.m3u8",
		"/hls/avc_aac_2audio.mp4/master-v1-da2.m3u8",
	} {
		r := mustRoute(t, uri)
		if r.DefaultAudio != 2 {
			t.Errorf("%s: DefaultAudio = %d, want 2", uri, r.DefaultAudio)
		}
		if !media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeVideo], 0) {
			t.Errorf("%s: v1 bit not set: %+v", uri, r.TracksMask)
		}
		if r.TracksMask[media.MediaTypeAudio][0] != 0 {
			t.Errorf("%s: v1 must clear the audio mask: %+v", uri, r.TracksMask)
		}
	}
	for _, uri := range []string{
		"/hls/avc_aac_2audio.mp4/master-v1-a1-da2.m3u8",
		"/hls/avc_aac_2audio.mp4/master-a1-da2-v1.m3u8",
	} {
		r := mustRoute(t, uri)
		if r.DefaultAudio != 2 {
			t.Errorf("%s: DefaultAudio = %d, want 2", uri, r.DefaultAudio)
		}
		if !media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeVideo], 0) {
			t.Errorf("%s: v1 bit not set: %+v", uri, r.TracksMask)
		}
		if !media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeAudio], 0) {
			t.Errorf("%s: a1 bit not set: %+v", uri, r.TracksMask)
		}
	}

	// DASH manifests carry the same token.
	r = mustRoute(t, "/dash/avc_aac_2audio.mp4/manifest-da2.mpd")
	if r.Kind != KindDASHManifest || r.DefaultAudio != 2 {
		t.Fatalf("DASH manifest: kind=%v DefaultAudio=%d", r.Kind, r.DefaultAudio)
	}
	if r.TracksMask[media.MediaTypeAudio][0] != ^uint64(0) {
		t.Fatalf("DASH da-only must keep all audio bits: %+v", r.TracksMask)
	}

	// Parse-level bad numbers. A number past the type (da3 on a 2-audio file)
	// is not a grammar error: it is rejected by ServeTracks with 400 once the
	// asset is known.
	mustStatus(t, "/hls/avc_aac_2audio.mp4/master-da0.m3u8", 400)
	mustStatus(t, "/hls/avc_aac_2audio.mp4/master-da.m3u8", 400)
	mustStatus(t, "/hls/avc_aac_2audio.mp4/master-da65.m3u8", 400)

	// A bare request has no default audio.
	r = mustRoute(t, "/hls/avc_aac_2audio.mp4/master.m3u8")
	if r.DefaultAudio != 0 {
		t.Fatalf("master.m3u8 DefaultAudio = %d, want 0", r.DefaultAudio)
	}
}
