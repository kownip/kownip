// m3u8 playlist builders: the index (media) playlist and the master
// playlist.
//
// Ports m3u8_builder_build_index_playlist and
// m3u8_builder_build_master_playlist (vod/hls/m3u8_builder.c:385,1291)
// with their helpers, keeping the exact tag order and integer-only number
// formatting. The reference's quirks are the spec: EXTINF via
// m3u8_builder_format_double (no floats), TARGETDURATION rescaled to ms
// first then seconds and floored by ceil(max_segment_duration/1000),
// EXT-X-ALLOW-CACHE:YES always, EXT-X-VERSION 6 for fMP4, MEDIA-SEQUENCE =
// items[0].segment_index + 1, EXT-X-MAP for fMP4 only, ENDLIST on
// presentation end. No EXT-X-DISCONTINUITY-SEQUENCE, PROGRAM-DATE-TIME or
// INDEPENDENT-SEGMENTS anywhere in the reference — none here either.
package hls

import (
	"errors"
	"strconv"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/segment"
)

// errNoEncryption is returned when a playlist requests an encryption mode
// this package does not emit (M4: AES-128/SAMPLE-AES tags + key URIs).
var errEncryptionUnsupported = errors.New("hls: encrypted playlists not implemented")

// errNoSegments is returned for an empty segment-durations list, which the C
// never produces for a playable set (it would index items[0]).
var errNoSegments = errors.New("hls: no segment durations")

// errNoTracks is returned when a master playlist is requested for a set
// without audio/video tracks. The C answers VOD_BAD_REQUEST there
// (manifest_utils_get_adaptation_sets, vod/manifest_utils.c:943).
var errNoTracks = errors.New("hls: no audio/video tracks")

// Track is the per-track view the builders read off media_track_t. Only the
// fields that reach the manifests are carried; byte-serving state (frames,
// raw atoms) stays out.
type Track struct {
	MediaType        media.MediaType
	Index            uint32 // index within its media type
	CodecID          media.CodecID
	CodecName        string // RFC 6381, via codec.CodecName at the call site
	Bitrate          uint32
	AvgBitrate       uint32
	Width            uint16
	Height           uint16
	Timescale        uint32
	MinFrameDuration uint32 // video only; FRAME-RATE = timescale/min_frame_duration
	KeyFrameBitrate  uint32 // video only; 0 suppresses the I-frame variant
	TransferChr      uint8  // transfer_characteristics, for VIDEO-RANGE
	IsDovi           bool   // format == FORMAT_DVH1
	Channels         uint16 // audio only, for CHANNELS="..."
	Label            string // tags.label, for NAME="..."
	LangStr          string // tags.lang_str (RFC 5646), for LANGUAGE="..."
	DefaultSet       bool   // tags.is_default meaningful (C: is_default >= 0)
	IsDefault        bool
	// Forced is the container's forced-narrative flag (Matroska TrackFlagForced);
	// only subtitles set it, and the master renders FORCED=YES (task B1b).
	Forced bool
	// EmbeddedSubtitle marks a subtitle track carried inside the media file
	// (Matroska text subtitles, task B1b). Its rendition URL carries the
	// -t<N> token; a side-file .vtt asset keeps its un-tokened URL.
	EmbeddedSubtitle bool
	// TranscodeToken is the canonical -q token (without the dash) of a
	// transcoded rendition (B6). AppendTracksSpec appends it once, after every
	// track token, so the variant, index, segment and rendition URLs name the
	// transcode after their selection.
	TranscodeToken string
	// BandwidthOverride, when non-zero, replaces the BANDWIDTH a master
	// variant would compute from the track bitrates: a transcoded variant
	// advertises the encoder's cap, not the source's bitrate.
	BandwidthOverride uint64
	// CodecsOverride, when non-empty, replaces the CODECS value of a master
	// variant: a transcoded variant carries the output codecs, not the
	// source's.
	CodecsOverride string
	SequenceIndex  uint32 // file_info.source->sequence->index
	SequenceID       string // sequence->id, for -s<id>
	FileURI          string // file_info.uri, for absolute master URLs
}

// TrackFromMediaInfo adapts a demuxed track. codecName is the RFC 6381 name
// (codec.CodecName); sequence and file addressing is filled by the router
// (T8), which knows the request's sequences.
//
// containerDefaults says the demuxer carries a real per-track default flag
// (Matroska TrackFlagDefault, whose absent form means true). The master then
// follows the container instead of its "first group is default" fallback;
// ISO BMFF has no such flag, so callers pass false there and the old
// behaviour is unchanged.
func TrackFromMediaInfo(info *media.MediaInfo, index uint32, codecName string, containerDefaults bool) Track {
	t := Track{
		MediaType:        info.MediaType,
		Index:            index,
		CodecID:          info.CodecID,
		CodecName:        codecName,
		Bitrate:          info.Bitrate,
		AvgBitrate:       info.AvgBitrate,
		Timescale:        info.Timescale,
		MinFrameDuration: info.MinFrameDuration,
		Label:            info.Tags.Label,
		LangStr:          info.Tags.LangStr,
		FileURI:          "",
	}
	if containerDefaults {
		t.DefaultSet = true
		t.IsDefault = info.Tags.IsDefault
	}
	if info.Video != nil {
		t.Width = info.Video.Width
		t.Height = info.Video.Height
		t.KeyFrameBitrate = info.Video.KeyFrameBitrate
		t.TransferChr = info.Video.TransferChr
	}
	if info.Audio != nil {
		t.Channels = info.Audio.Channels
	}
	return t
}

// FormatDouble ports m3u8_builder_format_double (vod/hls/m3u8_builder.c:88):
// integer + fraction with exactly the scale's decimals, no floats. scale
// must be a power of 10 (1 or 1000 in practice).
func FormatDouble(n, scale uint32) string {
	intN := n / scale
	if scale == 1 {
		return strconv.FormatUint(uint64(intN), 10)
	}
	b := strconv.AppendUint(nil, uint64(intN), 10)
	b = append(b, '.')
	fraction := n % scale
	for s := scale / 10; ; {
		d := fraction / s
		b = append(b, byte('0'+d))
		fraction -= d * s
		if s == 1 {
			break
		}
		s /= 10
	}
	return string(b)
}

// PlaylistSet is the set-level view the index builder reads off media_set_t:
// the filtered tracks in order plus the playlist-shape flags.
type PlaylistSet struct {
	Tracks []*Track
	// UseDiscontinuity mirrors media_set.use_discontinuity (multi-clip sets
	// restart numbering per clip and get per-clip init segments).
	UseDiscontinuity bool
	// InitialClipIndex / HasInitialClip mirror media_set.initial_clip_index
	// != INVALID_CLIP_INDEX: the 0-based clip the playlist starts at, for
	// the -c<N> init-URI token (1-based on the wire).
	InitialClipIndex uint32
	HasInitialClip   bool
	// MediaTypeVOD mirrors media_set.type == MEDIA_SET_VOD.
	MediaTypeVOD bool
	// IsLiveEvent mirrors media_set.is_live_event.
	IsLiveEvent bool
	// PresentationEnd mirrors media_set.presentation_end.
	PresentationEnd bool
	// HasMultiSequences mirrors media_set.has_multi_sequences.
	HasMultiSequences bool
	// URI mirrors media_set.uri, for the absolute-URL fallback branch.
	URI string
}

// IndexParams are the inputs to BuildIndexPlaylist.
type IndexParams struct {
	Conf *Config
	// BaseURL prefixes MAP/init URIs ("" = relative). SegmentsBaseURL
	// prefixes segment URIs; the reference serves both absolute
	// (absolute_index_urls defaults on).
	BaseURL         string
	SegmentsBaseURL string
	Container       ContainerFormat
	Set             PlaylistSet
	// Durations is the run-length segment list from the segmenter
	// (estimate for index playlists under the reference config).
	Durations *segment.SegmentDurations
	// MaxSegmentDuration mirrors segmenter_conf.max_segment_duration (ms).
	MaxSegmentDuration uint32
	// Encryption must be EncNone; anything else fails closed (M4).
	Encryption EncryptionMethod
}

// hasVideoOrAudio reports whether the set carries video or audio tracks.
// Without either, the playlist is subtitle-only: no fMP4 tags, .vtt suffix
// (m3u8_builder_build_index_playlist, vod/hls/m3u8_builder.c:421-440).
func (p *IndexParams) hasVideoOrAudio() bool {
	for _, t := range p.Set.Tracks {
		if t == nil {
			continue
		}
		if t.MediaType == media.MediaTypeVideo || t.MediaType == media.MediaTypeAudio {
			return true
		}
	}
	return false
}

// BuildIndexPlaylist ports m3u8_builder_build_index_playlist
// (vod/hls/m3u8_builder.c:385-741).
func BuildIndexPlaylist(p *IndexParams) ([]byte, error) {
	if p.Encryption != EncNone {
		return nil, errEncryptionUnsupported
	}
	if p.Durations == nil || len(p.Durations.Items) == 0 {
		return nil, errNoSegments
	}

	// Build the tracks string (m3u8_builder_build_tracks_spec,
	// vod/hls/m3u8_builder.c:158).
	var suffix string
	container := p.Container
	if p.hasVideoOrAudio() {
		if container == ContainerMPEGTS {
			suffix = ".ts\n"
		} else {
			suffix = ".m4s\n"
		}
	} else {
		container = ContainerMPEGTS // do not output any fmp4-specific tags
		suffix = ".vtt\n"
	}
	nameSuffix := TracksSpec(p.Set.Tracks, p.Set.HasMultiSequences) + suffix
	initSpec := nameSuffix[:len(nameSuffix)-len(suffix)]

	scale := uint32(1)
	if p.Conf.M3U8Version >= 3 {
		scale = 1000
	}

	// TARGETDURATION: max over items, rescaled to ms first then seconds so
	// it is always round(max(durations)), floored by
	// ceil(max_segment_duration/1000) (m3u8_builder.c:553-573).
	var maxDur uint64
	for i := range p.Durations.Items {
		if d := p.Durations.Items[i].Duration; d > maxDur {
			maxDur = d
		}
	}
	target := media.RescaleTime(maxDur, p.Durations.Timescale, scale)
	target = media.RescaleTime(target, scale, 1)
	if floor := (uint64(p.MaxSegmentDuration) + 500) / 1000; floor > target {
		target = floor
	}

	var out []byte
	out = append(out, "#EXTM3U\n#EXT-X-TARGETDURATION:"...)
	out = strconv.AppendUint(out, target, 10)
	out = append(out, "\n#EXT-X-ALLOW-CACHE:YES\n"...)
	if p.Set.MediaTypeVOD {
		out = append(out, "#EXT-X-PLAYLIST-TYPE:VOD\n"...)
	} else if p.Set.IsLiveEvent {
		out = append(out, "#EXT-X-PLAYLIST-TYPE:EVENT\n"...)
	}

	version := p.Conf.M3U8Version
	if container == ContainerFMP4 {
		version = 6
	}
	out = append(out, "#EXT-X-VERSION:"...)
	out = strconv.AppendInt(out, int64(version), 10)
	out = append(out, "\n#EXT-X-MEDIA-SEQUENCE:"...)
	out = strconv.AppendUint(out, uint64(p.Durations.Items[0].SegmentIndex+1), 10)
	out = append(out, '\n')

	// Running 1-based -c counter for per-discontinuity MAPs, seeded past
	// the initial MAP (m3u8_builder.c:674-675: emit initial+1, keep
	// initial+2 for the next).
	clipIndex := uint32(0)
	if container == ContainerFMP4 {
		var clip uint32
		emitClip := false
		if p.Set.UseDiscontinuity && p.Set.HasInitialClip {
			clip = p.Set.InitialClipIndex + 1
			emitClip = true
		}
		out = appendExtXMap(out, p.Conf.InitPrefix, p.BaseURL, initSpec, emitClip, clip)
		clipIndex = clip + 1
	}

	for i := range p.Durations.Items {
		item := &p.Durations.Items[i]
		segmentIndex := item.SegmentIndex
		lastSegmentIndex := segmentIndex + item.RepeatCount

		if item.Discontinuity {
			out = append(out, "#EXT-X-DISCONTINUITY\n"...)
			if container == ContainerFMP4 && i > 0 && p.Set.HasInitialClip {
				out = appendExtXMap(out, p.Conf.InitPrefix, p.BaseURL, initSpec, true, clipIndex)
				clipIndex++
			}
		}

		// Zero-duration segments from key-frame alignment carry no URI
		// (m3u8_builder.c:703-707). Note the discontinuity tag above is
		// still emitted — the check comes after it in the C too.
		if item.Duration == 0 {
			continue
		}

		// First segment of the run emits a real EXTINF; repeats copy the
		// cached EXTINF bytes verbatim, swapping only the URI
		// (m3u8_builder.c:709-721).
		extinf := appendExtinf(nil, media.RescaleTime(item.Duration, p.Durations.Timescale, scale), scale)
		out = append(out, extinf...)
		out = AppendSegmentName(out, p.SegmentsBaseURL, p.Conf.SegmentPrefix, segmentIndex, nameSuffix)
		segmentIndex++
		for ; segmentIndex < lastSegmentIndex; segmentIndex++ {
			out = append(out, extinf...)
			out = AppendSegmentName(out, p.SegmentsBaseURL, p.Conf.SegmentPrefix, segmentIndex, nameSuffix)
		}
	}

	if p.Set.PresentationEnd {
		out = append(out, "#EXT-X-ENDLIST\n"...)
	}
	return out, nil
}

// appendExtXMap writes one #EXT-X-MAP line: base + init prefix +
// optional -c<N> (discontinuity mode with a valid initial clip,
// m3u8_builder.c:671-676,690-700) + track spec + .mp4 (m3u8_builder.c:51-52).
func appendExtXMap(out []byte, initPrefix, baseURL, initSpec string, emitClip bool, clip uint32) []byte {
	out = append(out, "#EXT-X-MAP:URI=\""...)
	out = append(out, baseURL...)
	out = append(out, initPrefix...)
	if emitClip {
		out = AppendClipSpec(out, clip)
	}
	out = append(out, initSpec...)
	out = append(out, ".mp4\"\n"...)
	return out
}

// appendExtinf writes one #EXTINF:<dur>,\n with integer-only formatting
// (m3u8_builder_append_extinf_tag, vod/hls/m3u8_builder.c:133). duration
// arrives as the uint64 rescale_time product and narrows to the uint32 the
// C formatter takes — manifest durations are milliseconds, so this never
// overflows in practice.
func appendExtinf(out []byte, duration uint64, scale uint32) []byte {
	out = append(out, "#EXTINF:"...)
	out = append(out, FormatDouble(uint32(duration), scale)...)
	out = append(out, ",\n"...)
	return out
}
