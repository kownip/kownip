// The -t<N> and -dt<N> tokens (task B1b, phase b-1).
//
// -t<N> selects subtitle track N of an MKV's embedded text subtitles. Like the
// v/a tokens it CLEARS every type's mask first (so `master-v1-a1-t2.m3u8`
// selects exactly video 1, audio 1 and subtitle 2, and a bare `t2` is a
// subtitle-only request); `t0` means every subtitle track.
//
// -dt<N> is the subtitle counterpart of -da<N>: it does NOT clear the
// descriptor's masks, so `master-dt2.m3u8` lists every track and marks
// subtitle 2 as the rendition default.
package httpx

import (
	"testing"

	"github.com/kownip/vod/internal/media"
)

func subtitleBit(r *Route, bit uint32) bool {
	return media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeSubtitle], bit)
}

func TestParseSubtitleTrackToken(t *testing.T) {
	r := mustRoute(t, "/hls/avc_aac.mp4/master-v1-a1-t2.m3u8")
	if r.Kind != KindHLSMaster {
		t.Fatalf("kind = %v", r.Kind)
	}
	if !media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeVideo], 0) {
		t.Errorf("v1 bit missing: %+v", r.TracksMask)
	}
	if !media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeAudio], 0) {
		t.Errorf("a1 bit missing: %+v", r.TracksMask)
	}
	if !subtitleBit(r, 1) {
		t.Errorf("t2 bit missing: %+v", r.TracksMask)
	}
	if subtitleBit(r, 0) || subtitleBit(r, 2) {
		t.Errorf("t2 must select only subtitle 2: %+v", r.TracksMask)
	}

	// A t token clears every mask first, like v/a: a bare t2 is a
	// subtitle-only request.
	r = mustRoute(t, "/hls/avc_aac.mp4/index-t2.m3u8")
	if r.TracksMask[media.MediaTypeVideo][0] != 0 || r.TracksMask[media.MediaTypeAudio][0] != 0 {
		t.Errorf("t2 must clear the A/V masks: %+v", r.TracksMask)
	}
	if !subtitleBit(r, 1) {
		t.Errorf("t2 bit missing: %+v", r.TracksMask)
	}

	// t0 selects every subtitle track; order-insensitive with v/a.
	r = mustRoute(t, "/dash/avc_aac.mp4/manifest-t0-v1.mpd")
	if !media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeVideo], 0) {
		t.Errorf("v1 bit missing: %+v", r.TracksMask)
	}
	if r.TracksMask[media.MediaTypeSubtitle][0] != ^uint64(0) {
		t.Errorf("t0 must select every subtitle track: %+v", r.TracksMask)
	}

	// The -t token composes with the -x<N> version token.
	r = mustRoute(t, "/dash/avc_aac.mp4/init-t2-x3.mp4")
	if r.Kind != KindDASHInit || r.Version != 2 {
		t.Fatalf("DASH init with t2-x3: %+v", r)
	}
}

func TestParseDefaultSubtitleToken(t *testing.T) {
	r := mustRoute(t, "/hls/avc_aac.mp4/master-dt2.m3u8")
	if r.Kind != KindHLSMaster {
		t.Fatalf("kind = %v", r.Kind)
	}
	if r.DefaultSubtitle != 2 {
		t.Fatalf("DefaultSubtitle = %d, want 2", r.DefaultSubtitle)
	}
	// A dt-only token keeps the master's multi-stream defaults.
	for mt := 0; mt < int(media.MediaTypeCount); mt++ {
		if r.TracksMask[mt][0] != ^uint64(0) {
			t.Fatalf("dt-only must keep all mask bits for type %d: %+v", mt, r.TracksMask)
		}
	}

	// Order-insensitive with every other token.
	for _, uri := range []string{
		"/hls/avc_aac.mp4/master-dt2-v1-a1.m3u8",
		"/hls/avc_aac.mp4/master-v1-a1-dt2.m3u8",
		"/hls/avc_aac.mp4/master-v1-dt2-a1.m3u8",
	} {
		r := mustRoute(t, uri)
		if r.DefaultSubtitle != 2 {
			t.Errorf("%s: DefaultSubtitle = %d, want 2", uri, r.DefaultSubtitle)
		}
		if !media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeVideo], 0) ||
			!media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeAudio], 0) {
			t.Errorf("%s: v1/a1 bits missing: %+v", uri, r.TracksMask)
		}
	}

	// DASH manifests carry the same token.
	r = mustRoute(t, "/dash/avc_aac.mp4/manifest-dt2.mpd")
	if r.Kind != KindDASHManifest || r.DefaultSubtitle != 2 {
		t.Fatalf("DASH manifest: kind=%v DefaultSubtitle=%d", r.Kind, r.DefaultSubtitle)
	}
	if r.TracksMask[media.MediaTypeSubtitle][0] != ^uint64(0) {
		t.Fatalf("DASH dt-only must keep all subtitle bits: %+v", r.TracksMask)
	}

	// Grammar errors, like da: 0, a missing number, and > MAX_TRACK_COUNT.
	mustStatus(t, "/hls/avc_aac.mp4/master-dt0.m3u8", 400)
	mustStatus(t, "/hls/avc_aac.mp4/master-dt.m3u8", 400)
	mustStatus(t, "/hls/avc_aac.mp4/master-dt65.m3u8", 400)

	// A bare request has no default subtitle.
	r = mustRoute(t, "/hls/avc_aac.mp4/master.m3u8")
	if r.DefaultSubtitle != 0 {
		t.Fatalf("master.m3u8 DefaultSubtitle = %d, want 0", r.DefaultSubtitle)
	}

	// A number past MAX_TRACK_COUNT on a track token parses (like v/a) and
	// leaves the subtitle mask empty; ServeTracks then answers 400 because no
	// track matches (pinned end-to-end in the subtitle serving tests).
	r = mustRoute(t, "/hls/avc_aac.mp4/master-t99.m3u8")
	if r.TracksMask[media.MediaTypeSubtitle][0] != 0 {
		t.Fatalf("t99 must set no subtitle bit: %+v", r.TracksMask)
	}
}
