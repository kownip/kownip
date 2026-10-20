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

// WebMInitBody returns the DASH WebM initialization segment for the request's
// track (route selects v<a> or a<a>), port of the module's mkv_builder init.
func (e *Engine) WebMInitBody(route *Route, asset *Asset) ([]byte, string, error) {
	return nil, "", NotImplemented("WebM output is not implemented yet (W7)")
}

// WebMFragmentBody returns one DASH WebM media fragment for the request's track.
func (e *Engine) WebMFragmentBody(route *Route, asset *Asset) ([]byte, string, error) {
	return nil, "", NotImplemented("WebM output is not implemented yet (W7)")
}
