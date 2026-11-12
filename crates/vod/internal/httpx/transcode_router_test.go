// Router table for the -q transcode token (B6, plan §5 and §7.2). One spec has
// exactly one spelling: a non-canonical token is a 400 like every other
// tokenize failure, and a valid token on a protocol or artifact v1 cannot
// transcode is a 404 wrapping ErrUnsupportedFormat.
package httpx

import (
	"errors"
	"net/http"
	"testing"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/transcode/spec"
	"github.com/kownip/vod/internal/verr"
)

func TestParseTranscodeRoutes(t *testing.T) {
	cases := []struct {
		name    string
		uri     string
		kind    Kind
		segment uint32
		spec    spec.Spec
		version uint32
	}{
		{
			"master with audio", "/hls/9f3a/master-v1-a2-qh720r3000.m3u8",
			KindHLSMaster, 0,
			spec.Spec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3000_000}, 0,
		},
		{
			"master burn pgs no audio", "/hls/9f3a/master-v1-qh1080r0b1.m3u8",
			KindHLSMaster, 0,
			spec.Spec{VideoCodec: "h264", MaxHeight: 1080, BurnSubtitle: 1}, 0,
		},
		{
			"media playlist", "/hls/9f3a/index-v1-a2-qh720r3000.m3u8",
			KindHLSIndex, 0,
			spec.Spec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3000_000}, 0,
		},
		{
			"segment", "/hls/9f3a/seg-1-v1-a2-qh720r3000.ts",
			KindHLSTS, 0,
			spec.Spec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3000_000}, 0,
		},
		{
			"segment four", "/hls/9f3a/seg-4-v1-a2-qh720r3000.ts",
			KindHLSTS, 3,
			spec.Spec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3000_000}, 0,
		},
		{
			"subtitle rendition playlist", "/hls/9f3a/index-v1-a2-t3-qh720r3000.m3u8",
			KindHLSIndex, 0,
			spec.Spec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3000_000}, 0,
		},
		{
			"subtitle rendition segment", "/hls/9f3a/seg-1-v1-a2-t3-qh720r3000.vtt",
			KindHLSVTT, 0,
			spec.Spec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3000_000}, 0,
		},
		{
			"before the version token", "/hls/9f3a/master-v1-a2-qh720r3000-x2.m3u8",
			KindHLSMaster, 0,
			spec.Spec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3000_000}, 1,
		},
		{
			"master on hlsfmp4", "/hlsfmp4/9f3a/master-v1-a2-qh720r3000.m3u8",
			KindHLSMaster, 0,
			spec.Spec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3000_000}, 0,
		},
		{
			"media playlist on hlsfmp4", "/hlsfmp4/9f3a/index-v1-a2-qh720r3000.m3u8",
			KindHLSIndex, 0,
			spec.Spec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3000_000}, 0,
		},
		{
			"fmp4 segment on hlsfmp4", "/hlsfmp4/9f3a/seg-3-v1-a2-qh720r3000.m4s",
			KindHLSFMP4, 2,
			spec.Spec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3000_000}, 0,
		},
		{
			"init on hlsfmp4", "/hlsfmp4/9f3a/init-v1-a2-qh720r3000.mp4",
			KindHLSInit, 0,
			spec.Spec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3000_000}, 0,
		},
		{
			"rendition segment on hlsfmp4", "/hlsfmp4/9f3a/seg-1-v1-a2-t3-qh720r3000.vtt",
			KindHLSVTT, 0,
			spec.Spec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3000_000}, 0,
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			r := mustRoute(t, tc.uri)
			if r.Kind != tc.kind || r.SegmentIndex != tc.segment {
				t.Fatalf("kind/segment = %v/%d, want %v/%d", r.Kind, r.SegmentIndex, tc.kind, tc.segment)
			}
			if r.Transcode == nil {
				t.Fatal("Transcode is nil")
			}
			if *r.Transcode != tc.spec {
				t.Errorf("spec = %+v, want %+v", *r.Transcode, tc.spec)
			}
			if r.Version != tc.version {
				t.Errorf("version = %d, want %d", r.Version, tc.version)
			}
		})
	}
}

// TestTranscodeExplicitTrackSelection pins D13 at the router: the -q request
// means what it names. No audio token = no audio; no video token = no video.
func TestTranscodeExplicitTrackSelection(t *testing.T) {
	r := mustRoute(t, "/hls/9f3a/master-v1-qh1080r0b1.m3u8")
	if !media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeVideo], 0) {
		t.Error("v1 did not select video track 0")
	}
	for i := uint32(0); i < 8; i++ {
		if media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeAudio], i) {
			t.Errorf("audio bit %d is set; a -q master without an a-token means no audio", i)
		}
	}
	if media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeSubtitle], 0) {
		t.Error("subtitle bit 0 is set; a -q request only carries what it names")
	}

	r = mustRoute(t, "/hls/9f3a/seg-1-v1-a2-qh720r3000.ts")
	if !media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeVideo], 0) ||
		!media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeAudio], 1) {
		t.Fatalf("v1-a2 must select exactly video 0 and audio 1: %+v", r.TracksMask)
	}
	if media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeAudio], 0) {
		t.Error("a2 also selected audio 0")
	}

	// Without -q the descriptor defaults are untouched.
	r = mustRoute(t, "/hls/9f3a/index.m3u8")
	if r.Transcode != nil {
		t.Error("a remux route carries a transcode spec")
	}
	if !media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeVideo], 0) ||
		!media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeAudio], 0) {
		t.Errorf("remux defaults changed: %+v", r.TracksMask)
	}
}

func TestParseTranscodeBadTokens(t *testing.T) {
	// Every bad token is a 400, the same path as the other tokenize failures
	// (plan §7.2's list plus the token-placement errors).
	for _, uri := range []string{
		"/hls/9f3a/master-v1-a2-qh0720r3000.m3u8",      // leading zero
		"/hls/9f3a/master-v1-a2-qh720r03000.m3u8",      // leading zero
		"/hls/9f3a/master-v1-a2-qh720r3000b0.m3u8",     // b0
		"/hls/9f3a/master-v1-a2-qz720r3000.m3u8",       // unknown codec letter
		"/hls/9f3a/master-v1-a2-qh720.m3u8",            // missing r
		"/hls/9f3a/master-v1-a2-qh720r.m3u8",           // missing bitrate
		"/hls/9f3a/master-v1-a2-qhr3000.m3u8",          // missing height
		"/hls/9f3a/master-v1-a2-qh720r4294967296.m3u8", // K overflows 32 bits
		"/hls/9f3a/master-v1-a2-qh4294967296r1.m3u8",   // H overflows int
		"/hls/9f3a/master-v1-a2-qh720r1b.m3u8",         // empty burn number
		"/hls/9f3a/master-v1-a2-qh1r1.m3u8",            // height below 144
		"/hls/9f3a/master-v1-a2-qh721r1.m3u8",          // odd height
		"/hls/9f3a/master-v1-a2-qh720r99.m3u8",         // bitrate below 100 kbps
		"/hls/9f3a/master-v1-a2-qh-garbage.m3u8",       // q with no number
		"/hlsfmp4/9f3a/seg-1-v1-a2-qh0720r3000.m4s",    // leading zero
		"/hlsfmp4/9f3a/init-v1-qh720r50.mp4",           // bitrate below 100 kbps
		// The token must follow the track tokens.
		"/hls/9f3a/master-qh720r3000-v1.m3u8",
		"/hls/9f3a/seg-1-qh720r3000-v1-a2.ts",
	} {
		t.Run(uri, func(t *testing.T) {
			mustStatus(t, uri, http.StatusBadRequest)
		})
	}
}

func TestParseTranscodeUnsupportedFormat(t *testing.T) {
	// A valid token on a protocol or artifact v1 cannot transcode is a 404
	// wrapping ErrUnsupportedFormat. A transcoded stream's container follows
	// its location, so the .ts and .m4s spellings each belong to one location.
	for _, uri := range []string{
		"/dash/9f3a/manifest-v1-a2-qh720r3000.mpd",
		"/dash/9f3a/fragment-1-v1-qh720r3000.m4s",
		"/dash/9f3a/init-v1-qh720r3000.mp4",
		"/hls/9f3a/iframes-v1-qh720r3000.m3u8",
		"/hls/9f3a/init-v1-qh720r3000.mp4",
		"/hls/9f3a/seg-1-v1-qh720r3000.m4s",
		"/hlsfmp4/9f3a/iframes-v1-qh720r3000.m3u8",
		"/hlsfmp4/9f3a/seg-1-v1-a2-qh720r3000.ts",
	} {
		t.Run(uri, func(t *testing.T) {
			_, err := ParseRoute(uri)
			if err == nil {
				t.Fatalf("ParseRoute(%q) succeeded", uri)
			}
			if StatusCode(err) != http.StatusNotFound {
				t.Fatalf("ParseRoute(%q) status %d, want 404", uri, StatusCode(err))
			}
			if !errors.Is(err, verr.ErrUnsupportedFormat) {
				t.Errorf("ParseRoute(%q) error %v does not wrap ErrUnsupportedFormat", uri, err)
			}
		})
	}
}
