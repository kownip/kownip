// WebM output (DASH WebM init segments and fragments) — workstream W7.
//
// STATUS: interface frozen by the harness owner before W7 started, so that W7
// never has to edit internal/httpx/server/server.go (which another workstream is
// changing for subtitles at the same time). The bodies below are W7's to
// implement; the signatures must not change without telling the owner.
//
// Contract, mirroring the fMP4 path (bodies.go):
//   - the returned contentType is what goes on the wire: "video/webm" for a
//     video-only representation and "audio/webm" for audio-only (measured against
//     the reference; a muxed representation is not produced by the module's DASH
//     packager);
//   - the body is the exact wire bytes, so Content-Length is len(body);
//   - errors are *StatusError from this package (NotImplemented/BadRequest/...).
//
// IMPORTANT — what the target is. The reference's own WebM VIDEO output does not
// decode (ffmpeg: "Cannot determine format of input 0:1 after EOF", rc=183, on
// init+fragment fetched from :8001; measured 2026-10-20, tests/README.md F1).
// Its timing tables are internally consistent, which is why the timing verifier
// passes it. So byte-equality with the reference is NOT the goal for WebM video:
// the goal is spec-correct bytes that (a) pass the H1 timing verifier and (b)
// decode cleanly under tests/player/validate_playback.py. Copying the reference
// here would copy a defect.
package httpx

import (
	"fmt"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/webm"
)

// webmContentType ports the DASH WebM mime table rows
// (vod/dash/dash_packager.c:288-298): video/webm for VP8/VP9/AV1,
// audio/webm for Vorbis/Opus. There is no muxed representation (the WebM
// descriptors carry REQUEST_FLAG_SINGLE_TRACK).
func webmContentType(track *media.Track) string { // port of dash_codecs[] webm rows (vod/dash/dash_packager.c:283-303)
	if track.MediaInfo.MediaType == media.MediaTypeVideo {
		return "video/webm"
	}
	return "audio/webm"
}

// canonicalWebMURI rebuilds the request URI the TrackUID derives from. The C
// hashes the nginx request URI (path, no host, no query:
// ngx_http_vod_dash.c:308-313), which this server sees as r.URL.Path — but
// the Route no longer carries it (router.go), so it is rebuilt from the
// parsed tokens in canonical form: /local/dash/content/<file>/<name>.webm
// with -v/-a index, optional -c clip index, and -x version, mirroring the
// filename grammar (router.go: tokenize).
//
// Exactness caveat (documented, unverifiable): a client may spell the same
// request non-canonically ("-v01-" for "-v1-"), which the C would hash
// differently. Nothing verifies UID values — the timing parser reads the
// UID but never compares it, and players ignore it — so canonical form is
// sufficient; it matches the reference byte-for-byte for canonically
// spelled requests (pinned by TestTrackUIDMatchesReference in
// internal/webm, against a live :8001 value).
func canonicalWebMURI(route *Route, track *media.Track, isInit bool) string {
	var dir string
	switch route.Proto {
	case ProtoHLS:
		dir = "hls"
	case ProtoHLSFMP4:
		dir = "hlsfmp4"
	default:
		dir = "dash"
	}
	name := "init"
	if !isInit {
		name = fmt.Sprintf("fragment-%d", route.SegmentIndex+1)
	}
	if route.ClipIndex != invalidClipIndex {
		name += fmt.Sprintf("-c%d", route.ClipIndex+1)
	}
	switch track.MediaInfo.MediaType {
	case media.MediaTypeVideo:
		name += fmt.Sprintf("-v%d", track.Index+1)
	case media.MediaTypeAudio:
		name += fmt.Sprintf("-a%d", track.Index+1)
	}
	name += fmt.Sprintf("-x%d", route.Version+1)
	// Deliberately the LEGACY spelling, whatever the public grammar is: the
	// TrackUID derived from this string is part of the init segment's bytes, so
	// a grammar change must not change those bytes (pinned by
	// TestWebMInitBytesStableAcrossGrammar in the root package).
	return fmt.Sprintf("/local/%s/content/%s/%s.webm", dir, route.ID, name)
}

// WebMInitBody returns the DASH WebM initialization segment for the request's
// track (route selects v<a> or a<a>), port of the module's mkv_builder init.
func (e *Engine) WebMInitBody(route *Route, asset *Asset) ([]byte, string, error) {
	tracks, err := e.ServeTracks(route, asset)
	if err != nil {
		return nil, "", err
	}
	if len(tracks) != 1 {
		return nil, "", BadRequest("got %d streams while only a single stream is supported", len(tracks))
	}
	if route.ClipIndex != invalidClipIndex && route.ClipIndex != 0 {
		return nil, "", BadRequest("invalid clip index")
	}
	track := &tracks[0]
	// port of mkv_write_info's duration input (mkv_builder.c:218): the
	// track's full duration in milliseconds (declared, not frame extent).
	body, err := webm.BuildInitSegment(webm.InitParams{
		Track:    *track,
		TrackUID: webm.TrackUIDFromURI(canonicalWebMURI(route, track, true)),
	})
	if err != nil {
		return nil, "", BadRequest("%s", err.Error())
	}
	return body, webmContentType(track), nil
}

// WebMFragmentBody returns one DASH WebM media fragment for the request's track.
func (e *Engine) WebMFragmentBody(route *Route, asset *Asset) ([]byte, string, error) {
	tracks, err := e.ServeTracks(route, asset)
	if err != nil {
		return nil, "", err
	}
	if len(tracks) != 1 {
		return nil, "", BadRequest("got %d streams while only a single stream is supported", len(tracks))
	}
	track := &tracks[0]
	// Segment accounting mirrors FragmentBody (bodies.go): the request
	// tracks' frame extent, not the asset duration, so a representation
	// whose frames end early 404s past its own end exactly like the fMP4
	// path (and like the MPD's D8 frame-extent timelines).
	startMs, endMs, ok := e.SegmentRange(initDurationMillis(tracks), route.SegmentIndex)
	if !ok {
		return nil, "", NotFound("no matching streams were found, probably invalid segment index")
	}
	startTick := startMs * uint64(route.Desc.Timescale) / 1000
	endTick := endMs * uint64(route.Desc.Timescale) / 1000
	frames, firstDTS, _, _ := sliceFrames(track, startTick, endTick)
	// C1: one span read covers the selected samples (MP4); MKV slices the
	// retained window as before.
	src, base, err := e.sampleBuffer(asset, [][]media.Frame{frames})
	if err != nil {
		return nil, "", err
	}
	body, err := webm.AssembleFragment(webm.FragmentParams{
		Track:     *track,
		Frames:    frames,
		FirstDTS:  firstDTS,
		Timescale: route.Desc.Timescale,
		Read: func(f *media.Frame) ([]byte, error) {
			return fileSampleReader{src: src, base: base}.ReadFrame(f)
		},
	})
	if err != nil {
		return nil, "", err
	}
	return body, webmContentType(track), nil
}
