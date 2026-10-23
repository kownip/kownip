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
	"strings"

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

// embeddedSubtitleDoc returns the converted document of one served embedded
// subtitle track (Matroska text or MP4 mov_text; task B1b/B1c). SubDocs is
// keyed by the track's position in Asset.Tracks, not by its per-type Index, so
// the two are matched here.
func (e *Engine) embeddedSubtitleDoc(asset *Asset, t media.Track) *subtitles.Doc {
	if asset.SubDocs == nil {
		return nil
	}
	for i := range asset.Tracks {
		tr := &asset.Tracks[i]
		if tr.MediaInfo.MediaType != media.MediaTypeSubtitle || tr.Index != t.Index {
			continue
		}
		return asset.SubDocs[i]
	}
	return nil
}

// MediaRenditionTracks returns the asset's A/V rendition exactly as the media
// playlist of the same asset serves it: one track per A/V type (the
// index-v1-a1 selection), filtered by the HLS codec mask and rescaled to
// timescale. An embedded subtitle rendition derives its segment grid from
// these tracks, so it cannot drift from the media playlist (task B1b).
func (e *Engine) MediaRenditionTracks(asset *Asset, timescale uint32) ([]media.Track, error) {
	route := &Route{
		Kind: KindHLSIndex,
		Desc: RequestDesc{
			Flags:      ReqFlagSingleTrackPerMediaType,
			Class:      ClassManifest,
			CodecsMask: hlsSupportedCodecs | media.CodecFlag(media.CodecWebVTT),
			Timescale:  timescale,
		},
	}
	media.TrackMaskSetBit(&route.TracksMask[media.MediaTypeVideo], 0)
	media.TrackMaskSetBit(&route.TracksMask[media.MediaTypeAudio], 0)
	tracks, err := e.ServeTracks(route, asset)
	if err != nil {
		return nil, err
	}
	// A side-file WebVTT asset ignores the track masks and would come back
	// here as a "media rendition" with no A/V; drop it so every caller sees
	// the A/V set only (empty for a subtitle-only asset).
	av := make([]media.Track, 0, len(tracks))
	for i := range tracks {
		switch tracks[i].MediaInfo.MediaType {
		case media.MediaTypeVideo, media.MediaTypeAudio:
			av = append(av, tracks[i])
		}
	}
	return av, nil
}

// embeddedSubtitleWindow returns the media-time window an embedded subtitle
// segment covers. It uses exactly the grid the media playlist for this asset
// uses: the fixed encoder grid under -q, the video key-frame grid when HLS
// resolves to fMP4, the nominal grid otherwise, over the media rendition's
// duration (never a cue end).
func (e *Engine) embeddedSubtitleWindow(route *Route, asset *Asset, segIndex uint32) (startMs, endMs uint64, ok bool) {
	if route.Transcode != nil {
		// A transcoded stream is cut on the fixed encoder grid (plan D3) over
		// the output video timeline, not on the remux grid (nominal, or
		// key-frame-aligned for a source that would remux as fMP4). The -q
		// rendition playlist names exactly those windows, so the cue window
		// must match them or cues and segment boundaries disagree.
		total := transcodeGridMillis(asset)
		if total == 0 {
			return 0, 0, false
		}
		return TranscodeWindow(total, e.segConf.SegmentDuration, segIndex)
	}
	av, err := e.MediaRenditionTracks(asset, media.HLSTimescale)
	var total uint64
	if err == nil {
		total = TrackSetDurationMillis(av)
	}
	if total == 0 {
		total = asset.DurationMillis
	}
	if hlsSegmentsAligned(route, av) {
		return e.SegmentRangeAligned(asset, total, segIndex)
	}
	return e.SegmentRange(total, segIndex)
}

// transcodeGridMillis returns the timeline a -q playlist is built over: the
// first video track's duration, the same total the server's transcode
// playlist uses (transcodeVideoDuration). 0 means no video, so no -q grid.
func transcodeGridMillis(asset *Asset) uint64 {
	for i := range asset.Tracks {
		if asset.Tracks[i].MediaInfo.MediaType == media.MediaTypeVideo {
			return TrackSetDurationMillis(asset.Tracks[i : i+1])
		}
	}
	return 0
}

// SubtitleSegmentBody serves one HLS .vtt segment: the cues intersecting the
// segment's window, built by the subtitles package. A well-formed but
// out-of-range segment index has no clip ranges and 404s, exactly like media
// (seg-4.vtt on the 11 s corpus asset).
//
// Two sources reach this path: a side-file WebVTT asset (asset.Subtitle, the
// legacy shape) and an embedded Matroska text track converted at parse time
// (asset.SubDocs, task B1b). They differ only in the document and the grid:
// a side file keeps its own nominal timeline, an embedded track follows the
// media rendition's grid.
func (e *Engine) SubtitleSegmentBody(route *Route, asset *Asset) ([]byte, string, error) {
	track, err := e.subtitleTrack(route, asset)
	if err != nil {
		return nil, "", err
	}
	if asset.Subtitle != nil {
		startMs, endMs, ok := e.SegmentRange(subtitleDuration(asset), route.SegmentIndex)
		if !ok {
			return nil, "", NotFound("no matching streams were found, probably invalid segment index")
		}
		return subtitles.SegmentBody(asset.Subtitle, startMs, endMs), SubtitleContentType, nil
	}
	doc := e.embeddedSubtitleDoc(asset, track)
	if doc == nil {
		return nil, "", NotFound("no subtitle streams were found")
	}
	startMs, endMs, ok := e.embeddedSubtitleWindow(route, asset, route.SegmentIndex)
	if !ok {
		return nil, "", NotFound("no matching streams were found, probably invalid segment index")
	}
	return subtitles.SegmentBody(doc, startMs, endMs), SubtitleContentType, nil
}

// SubtitleFileBody serves the DASH whole-file sub-.vtt. For a side-file
// WebVTT asset it is the source bytes verbatim: the reference rebuilds the
// file through webvtt_builder_build, which for canonical inputs reproduces
// the source exactly, and returning the parsed bytes pins that identity. An
// embedded Matroska track is rendered from its converted document (header,
// every cue with its Tail), which is the same WebVTT the HLS segments carry.
func (e *Engine) SubtitleFileBody(route *Route, asset *Asset) ([]byte, string, error) {
	track, err := e.subtitleTrack(route, asset)
	if err != nil {
		return nil, "", err
	}
	if asset.Subtitle != nil {
		return asset.Data, SubtitleContentType, nil
	}
	doc := e.embeddedSubtitleDoc(asset, track)
	if doc == nil {
		return nil, "", NotFound("no subtitle streams were found")
	}
	return embeddedSubtitleFileBody(doc), SubtitleContentType, nil
}

// embeddedSubtitleFileBody renders a whole WebVTT file from a converted
// document: the document header, then every cue with its identifier, canonical
// timestamps and Tail (task B1b). The side-file path keeps serving the source
// bytes verbatim.
func embeddedSubtitleFileBody(doc *subtitles.Doc) []byte {
	var b strings.Builder
	b.WriteString(doc.Header)
	for _, c := range doc.Cues {
		if c.ID != "" {
			b.WriteString(c.ID)
			b.WriteString("\n")
		}
		b.WriteString(subtitles.FormatTimestamp(c.StartMs))
		b.WriteString(" --> ")
		b.WriteString(subtitles.FormatTimestamp(c.EndMs))
		b.WriteString(c.Tail)
	}
	out := b.String()
	for len(out) < subtitles.MinSegmentSize {
		out += "\n"
	}
	return []byte(out)
}
