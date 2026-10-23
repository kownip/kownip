// URL naming scheme for HLS: every filename is a prefix + track spec +
// extension, and manifests and router must agree on it byte for byte.
//
// Ports manifest_utils_append_tracks_spec (vod/manifest_utils.c:351),
// m3u8_builder_append_segment_name (vod/hls/m3u8_builder.c:117),
// m3u8_builder_append_index_url (vod/hls/m3u8_builder.c:774) and the
// m3u8_clip_index "-c%uD" fragment (vod/hls/m3u8_builder.c:53).
//
// Shapes (1-based everywhere):
//
//	track spec: [-s<seq-id> | -f<seq+1>][-v<idx+1>][-a<idx+1>]  (subtitles emit nothing)
//	segment:     seg-<index+1><trackspec>.(ts|m4s|vtt)
//	init (MAP):  init[-c<clip+1>]<trackspec>.mp4
//	index URL:   index<trackspec>.m3u8
//	iframes URL: iframes<trackspec>.m3u8
//	master URL:  master<trackspec>.m3u8
//
// There is no i<N>- index shift on the HLS side: that token exists only in
// the DASH SegmentTemplate path (dash_packager_write_segment_template,
// vod/dash/dash_packager.c:413-456). HLS discontinuity mode instead tags
// #EXT-X-DISCONTINUITY and gives each clip its own init URI via -c<N>.
package hls

import (
	"strconv"

	"github.com/kownip/vod/internal/media"
)

// vodInt32Len mirrors VOD_INT32_LEN (vod/common.h:103, NGX_INT32_LEN = 10):
// the bound on an inline -s sequence id before the writer falls back to -f.
const vodInt32Len = 10

// AppendTracksSpec ports manifest_utils_append_tracks_spec
// (vod/manifest_utils.c:351-401).
//
// tracks are in filtered order (for the index playlist) or in media-type
// order [video, audio, subtitle] with nils for absent types (for master
// variant/rendition URLs). Tracks whose media type is past audio (subtitles)
// emit nothing. The -s/-f sequence token is emitted only when multiSeq, once
// per sequence run.
func AppendTracksSpec(b []byte, tracks []*Track, multiSeq bool) []byte {
	var lastSeq = -1 // INVALID_SEQUENCE_INDEX sentinel; sequence indexes are >= 0
	token := ""
	for _, t := range tracks {
		if t == nil {
			continue
		}
		if token == "" {
			token = t.TranscodeToken
		}
		if multiSeq && int(t.SequenceIndex) != lastSeq {
			lastSeq = int(t.SequenceIndex)
			if t.SequenceID != "" && len(t.SequenceID) < vodInt32Len {
				b = append(b, '-', 's')
				b = append(b, t.SequenceID...)
			} else {
				b = append(b, '-', 'f')
				b = strconv.AppendUint(b, uint64(t.SequenceIndex+1), 10)
			}
		}
		switch t.MediaType {
		case media.MediaTypeVideo:
			b = append(b, '-', 'v')
		case media.MediaTypeAudio:
			b = append(b, '-', 'a')
		case media.MediaTypeSubtitle:
			// Task B1b: an embedded subtitle rendition is addressed by the
			// -t<N> token (per-type Number, 1-based). A side-file .vtt asset
			// keeps the reference's "subtitles emit nothing" shape and its
			// un-tokened URLs.
			if !t.EmbeddedSubtitle {
				continue
			}
			b = append(b, '-', 't')
		default:
			continue // must match MEDIA_TYPE_xxx order
		}
		b = strconv.AppendUint(b, uint64(t.Index+1), 10)
	}
	// One token per URL even though every A/V track of a transcoded set
	// carries it: the -q token names the stream, not a track.
	if token != "" {
		b = append(b, '-')
		b = append(b, token...)
	}
	return b
}

// TracksSpec returns the track spec as a string.
func TracksSpec(tracks []*Track, multiSeq bool) string {
	return string(AppendTracksSpec(nil, tracks, multiSeq))
}

// AppendSegmentName ports m3u8_builder_append_segment_name
// (vod/hls/m3u8_builder.c:117-131): base + prefix + "-" + (index+1) + suffix.
//
// suffix carries the track spec, the extension and the trailing newline
// (e.g. "-v1-a1.ts\n"), exactly as the C threads name_suffix through.
func AppendSegmentName(b []byte, base, prefix string, segmentIndex uint32, suffix string) []byte {
	b = append(b, base...)
	b = append(b, prefix...)
	b = append(b, '-')
	b = strconv.AppendUint(b, uint64(segmentIndex+1), 10)
	b = append(b, suffix...)
	return b
}

// AppendClipSpec appends the m3u8_clip_index "-c%uD" fragment
// (vod/hls/m3u8_builder.c:53). clipIndex1Based is already 1-based
// (initial_clip_index + 1 at the call sites, m3u8_builder.c:674,697).
func AppendClipSpec(b []byte, clipIndex1Based uint32) []byte {
	b = append(b, '-', 'c')
	return strconv.AppendUint(b, uint64(clipIndex1Based), 10)
}

// AppendIndexURL ports m3u8_builder_append_index_url
// (vod/hls/m3u8_builder.c:774-824): the index/iframes/master variant URL.
//
// With an empty baseURL the URL is relative ("index-v1-a1.m3u8"). With an
// absolute baseURL that ends in '/' the base is prepended verbatim. With an
// absolute baseURL that does not end in '/', the track's file URI (or the
// set URI when tracks span files) is spliced between base and prefix — the
// branch the C takes when base_url holds a host without the request dir.
func AppendIndexURL(b []byte, prefix string, tracks []*Track, multiSeq bool, baseURL, setURI string) []byte {
	if baseURL != "" {
		b = append(b, baseURL...)
		if baseURL[len(baseURL)-1] != '/' {
			main, sub := mainAndSubTracks(tracks)
			if main != nil && main.FileURI != "" &&
				(sub == nil || sub.FileURI == main.FileURI) {
				b = append(b, main.FileURI...)
			} else {
				b = append(b, setURI...)
			}
			b = append(b, '/')
		}
	}
	b = append(b, prefix...)
	b = AppendTracksSpec(b, tracks, multiSeq)
	b = append(b, ".m3u8"...)
	return b
}

// mainAndSubTracks ports the main/sub track lookup at the top of
// m3u8_builder_append_index_url (vod/hls/m3u8_builder.c:787-796): the first
// non-nil track in media-type order is main; when main is video, the audio
// track (if any) is sub.
func mainAndSubTracks(tracks []*Track) (main, sub *Track) {
	for _, t := range tracks {
		if t != nil {
			main = t
			break
		}
	}
	if main != nil && main.MediaType == media.MediaTypeVideo {
		for _, t := range tracks {
			if t != nil && t.MediaType == media.MediaTypeAudio {
				sub = t
				break
			}
		}
	}
	return main, sub
}
