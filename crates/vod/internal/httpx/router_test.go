// Router table tests: URI -> Route, plus the reference's status classes for
// malformed requests. Ports of the parse expectations in
// ngx_http_vod_hls_parse_uri_file_name (ngx_http_vod_hls.c:1205),
// ngx_http_vod_dash_parse_uri_file_name (ngx_http_vod_dash.c:576) and
// ngx_http_vod_parse_uri_file_name (ngx_http_vod_request_parse.c:209).
package httpx

import (
	"net/http"
	"testing"

	"github.com/kownip/vod/internal/media"
)

func mustRoute(t *testing.T, uri string) *Route {
	t.Helper()
	r, err := ParseRoute(uri)
	if err != nil {
		t.Fatalf("ParseRoute(%q): %v", uri, err)
	}
	return r
}

func mustStatus(t *testing.T, uri string, code int) {
	t.Helper()
	_, err := ParseRoute(uri)
	if err == nil {
		t.Fatalf("ParseRoute(%q): expected status %d, got success", uri, code)
	}
	if StatusCode(err) != code {
		t.Fatalf("ParseRoute(%q): status %d, want %d (%v)", uri, StatusCode(err), code, err)
	}
}

func TestParseHLS(t *testing.T) {
	r := mustRoute(t, "/hls/avc_aac.mp4/index-v1-a1.m3u8")
	if r.Kind != KindHLSIndex || r.ID != "avc_aac.mp4" {
		t.Fatalf("kind/file = %v/%q", r.Kind, r.ID)
	}
	if !media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeVideo], 0) ||
		!media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeAudio], 0) {
		t.Fatalf("default mask must select track 0 of each type: %+v", r.TracksMask)
	}

	r = mustRoute(t, "/hlsfmp4/avc_aac.mp4/seg-1-v1-a1.m4s")
	if r.Kind != KindHLSFMP4 || r.SegmentIndex != 0 {
		t.Fatalf("seg route = %+v", r)
	}

	r = mustRoute(t, "/hlsfmp4/avc_aac.mp4/seg-4-v1-a1.m4s")
	if r.SegmentIndex != 3 {
		t.Fatalf("1-based segment index: got %d", r.SegmentIndex)
	}

	r = mustRoute(t, "/hlsfmp4/avc_aac.mp4/init-v1-a1.mp4")
	if r.Kind != KindHLSInit {
		t.Fatalf("kind = %v", r.Kind)
	}

	r = mustRoute(t, "/hlsfmp4/avc_aac.mp4/master.m3u8")
	if r.Kind != KindHLSMaster {
		t.Fatalf("kind = %v", r.Kind)
	}
	// Master allows multi streams per type: every bit set.
	if r.TracksMask[media.MediaTypeVideo][0] != ^uint64(0) {
		t.Fatalf("master mask must select all tracks: %+v", r.TracksMask)
	}

	// Bare index selects track 0 of each type (defaults).
	r = mustRoute(t, "/hls/avc_aac.mp4/index.m3u8")
	if r.Kind != KindHLSIndex {
		t.Fatalf("kind = %v", r.Kind)
	}
}

func TestParseDASH(t *testing.T) {
	r := mustRoute(t, "/dash/avc_aac.mp4/manifest.mpd")
	if r.Kind != KindDASHManifest {
		t.Fatalf("kind = %v", r.Kind)
	}

	r = mustRoute(t, "/dash/avc_aac.mp4/fragment-1-v1-x3.m4s")
	if r.Kind != KindDASHFragment || r.SegmentIndex != 0 {
		t.Fatalf("fragment route = %+v", r)
	}
	if !media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeVideo], 0) {
		t.Fatalf("fragment must select video 1: %+v", r.TracksMask)
	}
	if r.Version != 2 {
		t.Fatalf("the -x3 suffix is a version token (3-1): got %d", r.Version)
	}

	r = mustRoute(t, "/dash/avc_aac.mp4/init-a1-x3.mp4")
	if r.Kind != KindDASHInit {
		t.Fatalf("kind = %v", r.Kind)
	}
	if !media.TrackMaskIsBitSet(&r.TracksMask[media.MediaTypeAudio], 0) {
		t.Fatalf("init must select audio 1: %+v", r.TracksMask)
	}

	// The -i<N> index shift adds onto the segment index (DASH-only token,
	// dash_packager.c:427-433): fragment-<n>-i<shift>-<spec>.
	r = mustRoute(t, "/dash/avc_aac.mp4/fragment-3-i2-v1-x3.m4s")
	if r.SegmentIndex != 2+2 {
		t.Fatalf("shifted index: got %d", r.SegmentIndex)
	}

	// -c<N> clip token on init requests.
	r = mustRoute(t, "/dash/avc_aac.mp4/init-c1-v1-x3.mp4")
	if r.ClipIndex != 0 {
		t.Fatalf("clip index: got %d", r.ClipIndex)
	}

	// -f<N> / -s<id> sequence selectors: validated and ignored for a
	// single-sequence asset (backlog A3; the reference serves f2/s0/s9 and
	// index/init/segment variants identically, and rejects f0).
	for _, uri := range []string{
		"/dash/avc_aac.mp4/fragment-1-f2-v1-x3.m4s",
		"/dash/avc_aac.mp4/fragment-1-s2-v1-x3.m4s",
		"/dash/avc_aac.mp4/fragment-3-f9-v1-x3.m4s",
		"/dash/avc_aac.mp4/init-s2-v1-x3.mp4",
		"/hls/avc_aac.mp4/seg-1-s2-v1-a1.ts",
		"/hls/avc_aac.mp4/index-s2-v1-a1.m3u8",
		"/hlsfmp4/avc_aac.mp4/seg-1-s2-v1-a1.m4s",
	} {
		if _, err := ParseRoute(uri); err != nil {
			t.Errorf("ParseRoute(%q): %v", uri, err)
		}
	}
	// f0 is rejected by the reference (first digit must be 1..9), and a
	// three-digit index is too big.
	mustStatus(t, "/dash/avc_aac.mp4/fragment-1-f0-v1-x3.m4s", 400)
	mustStatus(t, "/dash/avc_aac.mp4/fragment-1-f33-v1-x3.m4s", 400)
}

func TestMalformedStatusClasses(t *testing.T) {
	// Bad segment index (seg-0): VOD_BAD_REQUEST -> 400.
	mustStatus(t, "/hlsfmp4/avc_aac.mp4/seg-0-v1-a1.m4s", 400)
	// Unknown extension: "unidentified request" -> 400.
	mustStatus(t, "/hlsfmp4/avc_aac.mp4/seg-1-v1-a1.foo", 400)
	mustStatus(t, "/hlsfmp4/avc_aac.mp4/whatever.bin", 400)
	// Unknown m3u8 prefix: "unidentified m3u8 request" -> 400.
	mustStatus(t, "/hlsfmp4/avc_aac.mp4/masterx-v1.m3u8", 400)
	// Trailing garbage: "did not consume the whole name" -> 400.
	mustStatus(t, "/hlsfmp4/avc_aac.mp4/index-v1-a1-zzz.m3u8", 400)
	// Unknown proto: no location -> 404.
	mustStatus(t, "/other/avc_aac.mp4/index.m3u8", 404)
	mustStatus(t, "/rtmp/avc_aac.mp4/index.m3u8", 404)
	// Path traversal: 404, never escapes the root.
	mustStatus(t, "/hls/../secret/index.m3u8", 404)
}

func TestMasksMatchCodecFlags(t *testing.T) {
	// The router's restated HLS masks must equal the canonical CodecFlag
	// math (internal/hls/requests.go is the canonical copy; this pins the
	// transcription against drift).
	if hlsSupportedCodecsMP4 != media.CodecFlag(media.CodecAVC)|
		media.CodecFlag(media.CodecHEVC)|
		media.CodecFlag(media.CodecAV1)|
		media.CodecFlag(media.CodecAAC)|
		media.CodecFlag(media.CodecAC3)|
		media.CodecFlag(media.CodecEAC3)|
		media.CodecFlag(media.CodecMP3)|
		media.CodecFlag(media.CodecDTS)|
		media.CodecFlag(media.CodecFLAC) {
		t.Fatalf("MP4 mask drifted: %x", hlsSupportedCodecsMP4)
	}
	if hlsSupportedCodecsTS != media.CodecFlag(media.CodecAVC)|
		media.CodecFlag(media.CodecHEVC)|
		media.CodecFlag(media.CodecAAC)|
		media.CodecFlag(media.CodecAC3)|
		media.CodecFlag(media.CodecEAC3)|
		media.CodecFlag(media.CodecMP3)|
		media.CodecFlag(media.CodecDTS) {
		t.Fatalf("TS mask drifted: %x", hlsSupportedCodecsTS)
	}
	// Task A1 (backlog G2/G3): the DASH MP4 mask follows codecInfoFor, so
	// MP3, DTS and FLAC join the codecs the C mask originally listed.
	if dashSupportedCodecsMP4 != media.CodecFlag(media.CodecAVC)|
		media.CodecFlag(media.CodecHEVC)|
		media.CodecFlag(media.CodecAAC)|
		media.CodecFlag(media.CodecAC3)|
		media.CodecFlag(media.CodecEAC3)|
		media.CodecFlag(media.CodecMP3)|
		media.CodecFlag(media.CodecDTS)|
		media.CodecFlag(media.CodecFLAC) {
		t.Fatalf("DASH MP4 mask drifted: %x", dashSupportedCodecsMP4)
	}
}

// TestParseNewGrammar pins the stage-2b grammar: exactly three path segments,
// proto/id/artifact, with each segment percent-decoded on its own.
func TestParseNewGrammar(t *testing.T) {
	r := mustRoute(t, "/hls/avc_aac.mp4/index-v1-a1.m3u8")
	if r.Kind != KindHLSIndex || r.ID != "avc_aac.mp4" {
		t.Fatalf("kind/file = %v/%q", r.Kind, r.ID)
	}

	r = mustRoute(t, "/hlsfmp4/avc_aac.mp4/seg-4-v1-a1.m4s")
	if r.Kind != KindHLSFMP4 || r.SegmentIndex != 3 {
		t.Fatalf("seg route = %+v", r)
	}

	r = mustRoute(t, "/dash/avc_aac.mp4/manifest.mpd")
	if r.Kind != KindDASHManifest {
		t.Fatalf("kind = %v", r.Kind)
	}

	// The id is one opaque segment: a space, unicode and a literal '%' survive
	// percent-decoding.
	for _, c := range []struct{ uri, id string }{
		{"/hls/with%20space.mp4/master.m3u8", "with space.mp4"},
		{"/hls/caf%C3%A9.mp4/master.m3u8", "café.mp4"},
		{"/hls/100%25.mp4/master.m3u8", "100%.mp4"},
	} {
		if r := mustRoute(t, c.uri); r.ID != c.id {
			t.Errorf("%s: id = %q, want %q", c.uri, r.ID, c.id)
		}
	}

	// An escaped slash stays inside the id instead of adding a segment; the
	// Source refuses it (DirSource), not the router.
	if r := mustRoute(t, "/hls/a%2Fb/master.m3u8"); r.ID != "a/b" {
		t.Fatalf("%%2F id = %q, want %q", r.ID, "a/b")
	}
}

// TestNewGrammarRefusals covers the structural refusals of the new grammar.
// A path outside the grammar is a 404, the same class the reference used for
// a path outside its locations.
func TestNewGrammarRefusals(t *testing.T) {
	for _, uri := range []string{
		"",
		"/",
		"/hls",
		"/hls/avc_aac.mp4",
		"/hls/avc_aac.mp4/",
		"/hls//master.m3u8",
		"/hls/./master.m3u8",
		"/hls/../master.m3u8",
		"/hls/%2e%2e/master.m3u8",
		"/hls/a%00b/master.m3u8",
		"/hls/avc_aac.mp4/master.m3u8/extra",
		"/HLS/avc_aac.mp4/master.m3u8",
		"/rtmp/avc_aac.mp4/master.m3u8",
		"/hls/%zz/master.m3u8",
	} {
		mustStatus(t, uri, 404)
	}
}

// TestLegacyGrammarNotFound is new: paths in the pre-stage-2b grammar
// (/local/<proto>/content/<file>/<artifact>) are not served by the library
// handler any more (cmd/vod rewrites them for the dev commands).
func TestLegacyGrammarNotFound(t *testing.T) {
	for _, uri := range []string{
		"/local/hls/content/avc_aac.mp4/master.m3u8",
		"/local/hlsfmp4/content/avc_aac.mp4/seg-1-v1-a1.m4s",
		"/local/dash/content/avc_aac.mp4/manifest.mpd",
		"/hls/content/avc_aac.mp4/master.m3u8",
		"/local/content/master.m3u8",
	} {
		mustStatus(t, uri, 404)
	}
}

func TestFileKeyIncludesHost(t *testing.T) {
	// file_key hashes the Host header in front of the path
	// (ngx_http_vod_module.c:3972-3982): same file, two hosts, two entries.
	if fileKey("a.example", "/x.mp4") == fileKey("b.example", "/x.mp4") {
		t.Fatalf("host must participate in the cache key")
	}
	if fileKey("a.example", "/x.mp4") == fileKey("a.example", "/y.mp4") {
		t.Fatalf("path must participate in the cache key")
	}
}

var _ = http.StatusOK
