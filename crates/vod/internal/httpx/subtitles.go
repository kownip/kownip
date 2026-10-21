// Subtitle serving: HLS per-segment .vtt bodies and the DASH whole-file
// sub-.vtt body over side-file WebVTT assets (workstream T9).
//
// Ports ngx_http_vod_hls_handle_vtt_segment (ngx_http_vod_hls.c:981, via
// webvtt_builder_build with clip_relative_timestamps=FALSE) and
// ngx_http_vod_dash_handle_vtt_file (ngx_http_vod_dash.c:391, via
// webvtt_builder_build with clip_relative=use_discontinuity=FALSE for local
// single-file assets). Both handlers serve text/vtt; the segment body carries
// the cues intersecting the segment window with absolute timestamps, the
// whole-file body is the source bytes verbatim (byte-identical for canonical
// inputs, which is everything the reference emits).
package httpx

import (
	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/subtitles"
)

// SubtitleContentType is the content type of every served .vtt body
// (vtt_content_type, ngx_http_vod_hls.c / ngx_http_vod_dash.c).
const SubtitleContentType = "text/vtt"

// ResolveRFC5646 maps a 3-letter ISO-639 code to its RFC 5646 short name via
// the reference's language table (lang_get_rfc_5646_name,
// vod/language_code.c:135), returning "" for unresolvable codes. The DASH
// subtitle path needs it: subtitle tracks keep lang_str in ISO-639-2
// ("eng") while the WebVTT representation id takes the short name ("en").
func ResolveRFC5646(raw string) (short, label string) {
	return resolveLanguage(raw, "")
}

// subtitleTrack returns the asset's single subtitle track, filtered through
// the request's masks exactly like media (validate_streams applies to
// subtitle requests too: a .vtt segment on an A/V asset is 404 because no
// track matches, and a .ts segment on a subtitle asset is 404 because the
// subtitle codec is not in the TS mask).
func (e *Engine) subtitleTrack(route *Route, asset *Asset) (media.Track, error) {
	tracks, err := e.ServeTracks(route, asset)
	if err != nil {
		return media.Track{}, err
	}
	for _, t := range tracks {
		if t.MediaInfo.MediaType == media.MediaTypeSubtitle {
			return t, nil
		}
	}
	// The masks matched only non-subtitle tracks (e.g. seg-1-v1-a1.vtt on a
	// mixed asset were one to exist): single-track validation passed, but
	// there is no subtitle to serve.
	return media.Track{}, NotFound("no subtitle streams were found")
}

// subtitleDuration is the request-independent asset duration for subtitle
// requests: the max over subtitle tracks (the VTT duration estimate, in ms).
// It mirrors SegmentRange's per-request total but over subtitle tracks, so a
// subtitle-only asset segments on its own timeline rather than on the (empty)
// A/V one.
func subtitleDuration(asset *Asset) uint64 {
	var total uint64
	for i := range asset.Tracks {
		if asset.Tracks[i].MediaInfo.MediaType != media.MediaTypeSubtitle {
			continue
		}
		if uint64(asset.Tracks[i].MediaInfo.DurationMillis) > total {
			total = uint64(asset.Tracks[i].MediaInfo.DurationMillis)
		}
	}
	return total
}

// SubtitleSegmentBody serves one HLS .vtt segment: the cues intersecting the
// segment's window, built by the subtitles package. A well-formed but
// out-of-range segment index has no clip ranges and 404s, exactly like media
// (seg-4.vtt on the 11 s corpus asset).
func (e *Engine) SubtitleSegmentBody(route *Route, asset *Asset) ([]byte, string, error) {
	if asset.Subtitle == nil {
		return nil, "", NotFound("no subtitle streams were found")
	}
	if _, err := e.subtitleTrack(route, asset); err != nil {
		return nil, "", err
	}
	startMs, endMs, ok := e.SegmentRange(subtitleDuration(asset), route.SegmentIndex)
	if !ok {
		return nil, "", NotFound("no matching streams were found, probably invalid segment index")
	}
	return subtitles.SegmentBody(asset.Subtitle, startMs, endMs), SubtitleContentType, nil
}

// SubtitleFileBody serves the DASH whole-file sub-.vtt: the source bytes
// verbatim. The reference rebuilds the file through webvtt_builder_build,
// which for canonical inputs reproduces the source exactly (measured:
// byte-identical, cmp clean); returning the parsed bytes directly pins that
// identity instead of re-rendering it.
func (e *Engine) SubtitleFileBody(route *Route, asset *Asset) ([]byte, string, error) {
	if asset.Subtitle == nil {
		return nil, "", NotFound("no subtitle streams were found")
	}
	if _, err := e.subtitleTrack(route, asset); err != nil {
		return nil, "", err
	}
	return asset.Data, SubtitleContentType, nil
}
