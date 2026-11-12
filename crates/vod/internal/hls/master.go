// Master playlist builder: variants plus audio/subtitle renditions.
//
// Ports m3u8_builder_build_master_playlist (vod/hls/m3u8_builder.c:1291)
// with m3u8_builder_write_variants (1080), m3u8_builder_write_iframe_variants
// (1218), m3u8_builder_ext_x_media_tags_write (943),
// m3u8_builder_closed_captions_write (851) and m3u8_builder_write_video_range
// (1056), over a simplified adaptation-set computation that is exact for the
// assets this port serves (single sequence; multi-sequence ABR is a non-goal,
// PLAN.md §1).
//
// Adaptation-set semantics ported from manifest_utils_get_adaptation_sets
// (vod/manifest_utils.c:923): with the MUXED flag (the default unless
// force_unmuxed or SAMPLE-AES-CENC) all video tracks pair with the first
// audio track into one muxed set, and extra audio codec groups become
// alternative-audio renditions; without MUXED each codec group is its own
// set. Video groups split only by codec when MULTI_VIDEO_CODEC is set (the
// HLS master never sets it); audio groups split by codec (MULTI_AUDIO_CODEC,
// always set here) and additionally by label when the set is multi-audio
// (tracks with differing non-empty labels); subtitle groups split by label
// and drop label-less tracks.
package hls

import (
	"strconv"

	"github.com/kownip/vod/internal/media"
)

// Adaptation-set flags ported from vod/manifest_utils.h:8-14. Only the two
// the HLS master passes are used here (m3u8_builder.c:1318-1322); the rest
// are listed so the grouping helper stays honest.
const (
	adaptMuxed           = 0x1    // ADAPTATION_SETS_FLAG_MUXED
	adaptSingleLangTrack = 0x4    // ADAPTATION_SETS_FLAG_SINGLE_LANG_TRACK
	adaptMultiAudioCodec = 0x20   // ADAPTATION_SETS_FLAG_MULTI_AUDIO_CODEC
	adaptMultiAudio      = 0x1000 // internal: set is multi-audio by label
)

// ClosedCaption ports media_closed_captions_t (vod/media_set.h:111): one
// 608/708 service for the EXT-X-MEDIA CLOSED-CAPTIONS group.
type ClosedCaption struct {
	ID         string
	Label      string
	Language   string
	DefaultSet bool
	IsDefault  bool
}

// MuxedRow is one row of a muxed adaptation set: a main (video, or audio
// for audio-only sequences) track with its paired audio track. It mirrors
// the MEDIA_TYPE_COUNT-wide stride the C walks (m3u8_builder.c:1096-1114).
type MuxedRow struct {
	Video *Track
	Audio *Track
}

// AdaptationSets is the master builder's working set.
type AdaptationSets struct {
	Muxed    []MuxedRow // present when the MUXED flag applied
	Video    [][]*Track // per-group video sets (non-muxed mode)
	Audio    [][]*Track // per-group audio sets (alternative audio)
	Subtitle [][]*Track // per-group subtitle sets
}

// TotalCount mirrors adaptation_sets_t.total_count.
func (a *AdaptationSets) TotalCount() int {
	n := len(a.Muxed)
	for _, g := range a.Video {
		n += len(g)
	}
	n += len(a.Audio) + len(a.Subtitle)
	return n
}

// isMultiAudio ports manifest_utils_is_multi_audio (vod/manifest_utils.c:788):
// two audio tracks with differing non-empty labels.
func isMultiAudio(tracks []*Track) bool {
	var label *string
	for _, t := range tracks {
		if t == nil || t.MediaType != media.MediaTypeAudio || t.Label == "" {
			continue
		}
		if label == nil {
			label = &t.Label
		} else if t.Label != *label {
			return true
		}
	}
	return false
}

// getAdaptationSets ports the grouping half of
// manifest_utils_get_adaptation_sets (vod/manifest_utils.c:923-1082) for the
// flag combinations the HLS master uses. Tracks are grouped in first-seen
// order (the C uses an rbtree keyed by hash, but insertion order into the
// list decides output order, and first-seen order matches it for distinct
// keys).
func getAdaptationSets(all []*Track, muxed bool) *AdaptationSets {
	flags := uint32(adaptSingleLangTrack | adaptMultiAudioCodec)
	if isMultiAudio(all) {
		flags |= adaptMultiAudio
	}

	var videoGroups, audioGroups, subGroups [][]*Track
	keyOf := func(t *Track) (codec uint32, label string) {
		switch t.MediaType {
		case media.MediaTypeVideo:
			return 0, "" // MULTI_VIDEO_CODEC never set by the HLS master
		case media.MediaTypeAudio:
			if flags&adaptMultiAudio != 0 {
				return uint32(t.CodecID), t.Label
			}
			return uint32(t.CodecID), ""
		default:
			return 0, t.Label
		}
	}
	addTo := func(groups *[][]*Track, t *Track) {
		ck, lb := keyOf(t)
		for i, g := range *groups {
			rk, rl := keyOf(g[0])
			if rk != ck || rl != lb {
				continue
			}
			// track_group_add_track (vod/manifest_utils.c:627):
			// subtitles keep one track per group; audio keeps one per
			// group only when MULTI_AUDIO+SINGLE_LANG_TRACK.
			switch t.MediaType {
			case media.MediaTypeSubtitle:
				return
			case media.MediaTypeAudio:
				if flags&(adaptMultiAudio|adaptSingleLangTrack) ==
					(adaptMultiAudio | adaptSingleLangTrack) {
					return
				}
			}
			(*groups)[i] = append(g, t)
			return
		}
		*groups = append(*groups, []*Track{t})
	}

	for _, t := range all {
		if t == nil {
			continue
		}
		switch t.MediaType {
		case media.MediaTypeVideo:
			addTo(&videoGroups, t)
		case media.MediaTypeAudio:
			addTo(&audioGroups, t)
		case media.MediaTypeSubtitle:
			if t.Label == "" {
				continue // track_group_key_init fails without a label
			}
			addTo(&subGroups, t)
		}
	}

	out := &AdaptationSets{}
	if muxed && len(videoGroups) > 0 {
		// manifest_utils_get_muxed_adaptation_set
		// (vod/manifest_utils.c:817): per sequence, each main-type track
		// paired with the sequence's audio ref (first audio here). With a
		// single sequence this is every video track × first audio.
		seqs := groupBySequence(all)
		for _, seq := range seqs {
			var main []*Track
			hasVideo := false
			for _, t := range seq {
				if t.MediaType == media.MediaTypeVideo {
					hasVideo = true
					break
				}
			}
			if hasVideo {
				for _, t := range seq {
					if t.MediaType == media.MediaTypeVideo {
						main = append(main, t)
					}
				}
			} else {
				for _, t := range seq {
					if t.MediaType == media.MediaTypeAudio {
						main = append(main, t)
					}
				}
			}
			audioRef := firstAudio(seq)
			if audioRef == nil && hasVideo {
				audioRef = firstAudio(all)
			}
			for _, m := range main {
				if hasVideo {
					out.Muxed = append(out.Muxed, MuxedRow{Video: m, Audio: audioRef})
				} else {
					out.Muxed = append(out.Muxed, MuxedRow{Audio: m})
				}
			}
		}
		if len(audioGroups) > 1 {
			out.Audio = audioGroups
		}
	} else {
		out.Video = videoGroups
		out.Audio = audioGroups
	}
	out.Subtitle = subGroups
	return out
}

// groupBySequence splits tracks into per-sequence runs in first-seen order.
// Single-sequence assets (everything this port serves) yield one group.
// Lookup uses a map but output order follows the order slice, so rendering
// stays deterministic (never range over the map on an output path).
func groupBySequence(all []*Track) [][]*Track {
	var seqs [][]*Track
	index := map[uint32]int{}
	for _, t := range all {
		if t == nil {
			continue
		}
		if i, ok := index[t.SequenceIndex]; ok {
			seqs[i] = append(seqs[i], t)
			continue
		}
		index[t.SequenceIndex] = len(seqs)
		seqs = append(seqs, []*Track{t})
	}
	return seqs
}

func firstAudio(tracks []*Track) *Track {
	for _, t := range tracks {
		if t != nil && t.MediaType == media.MediaTypeAudio {
			return t
		}
	}
	return nil
}

// MasterParams are the inputs to BuildMasterPlaylist.
type MasterParams struct {
	Conf *Config
	// BaseURL prefixes variant/rendition URIs ("" = relative). Absolute
	// master URLs default on in the reference (absolute_master_urls = 1).
	BaseURL string
	// MediaURI mirrors media_set.uri, for the absolute-URL fallback branch.
	MediaURI string
	Tracks   []*Track // filtered tracks, video-first
	// Container selects the iframe-playlist gate (iframes need MPEG-TS).
	Container ContainerFormat
	// SampleAesCENC mirrors encryption_method == HLS_ENC_SAMPLE_AES_CENC:
	// it forces unmuxed segments (m3u8_builder.c:1319-1322).
	SampleAesCENC bool
	// ClosedCaptionsSet mirrors closed_captions != NULL: when false no
	// CLOSED-CAPTIONS tag is emitted at all; when true with zero entries,
	// CLOSED-CAPTIONS=NONE; otherwise the group is rendered
	// (m3u8_builder.c:1192-1199).
	ClosedCaptionsSet bool
	ClosedCaptions    []ClosedCaption
	MediaTypeVOD      bool
	IsLiveEvent       bool
	// ClipCount mirrors timing.total_count for the iframe gate (<= 1).
	ClipCount            uint32
	AudioFilteringNeeded bool
	HasMultiSequences    bool
	// DefaultAudio is the 1-based per-type Number of the audio track that
	// becomes DEFAULT=YES in its rendition while every track stays listed
	// (the -da<N> token). Zero keeps the container flags (DefaultSet) or the
	// first-group fallback.
	DefaultAudio int
	// DefaultSubtitle is the 1-based per-type Number of the subtitle track
	// that becomes DEFAULT=YES (the -dt<N> token). Zero keeps the container
	// flag; unlike audio there is no first-group fallback — subtitles are off
	// by default (task B1b).
	DefaultSubtitle int
}

// BuildMasterPlaylist ports m3u8_builder_build_master_playlist
// (vod/hls/m3u8_builder.c:1291-1531).
func BuildMasterPlaylist(p *MasterParams) ([]byte, error) {
	muxed := !p.Conf.ForceUnmuxed && !p.SampleAesCENC
	sets := getAdaptationSets(p.Tracks, muxed)
	if muxed && len(sets.Audio) > 0 && sets.TotalCount() > 1 {
		// Deviation from the reference (m3u8_builder.c:1318-1322 keeps the
		// muxed variant alongside the AUDIO group): hls.js creates separate
		// audio/video SourceBuffers once an AUDIO group is advertised, then
		// the muxed init/segments arrive as an "audiovideo" track with no
		// SourceBuffer to append to — fatal bufferAppendError
		// (HlsJsTrackRemovedError). Fall back to the unmuxed shape the
		// reference emits under force_unmuxed_segments: a video-only
		// variant plus the AUDIO group.
		sets = getAdaptationSets(p.Tracks, false)
	}

	if len(sets.Muxed) == 0 && len(sets.Video) == 0 && len(sets.Audio) == 0 {
		return nil, errNoTracks
	}

	iframe := p.Conf.OutputIframesPlaylist &&
		(p.MediaTypeVOD || p.IsLiveEvent) &&
		p.ClipCount <= 1 &&
		p.Container != ContainerFMP4 &&
		!p.AudioFilteringNeeded &&
		(len(sets.Muxed) > 0 || len(sets.Video) > 0)

	var out []byte
	out = append(out, "#EXTM3U\n"...)

	alternativeAudio := len(sets.Audio) > 0 && sets.TotalCount() > 1
	if alternativeAudio {
		out = appendExtXMediaTags(out, p, sets.Audio, media.MediaTypeAudio)
	}
	if len(sets.Subtitle) > 0 {
		out = appendExtXMediaTags(out, p, sets.Subtitle, media.MediaTypeSubtitle)
	}
	if p.ClosedCaptionsSet && len(p.ClosedCaptions) > 0 {
		out = appendClosedCaptions(out, p.ClosedCaptions)
	}

	if alternativeAudio {
		seen := map[media.CodecID]bool{}
		for _, g := range sets.Audio {
			rep := g[0]
			if seen[rep.CodecID] {
				continue // m3u8_builder_get_audio_codec_count: one set per codec
			}
			seen[rep.CodecID] = true
			out = appendVariants(out, p, sets, rep)
		}
	} else {
		out = appendVariantsAudio(out, p, sets)
	}

	if iframe {
		out = appendIframeVariants(out, p, sets)
	}
	return out, nil
}

// appendVariantsAudio selects the group-audio track per the C's single-set
// path (m3u8_builder.c:1499-1507) and writes the variants.
func appendVariantsAudio(out []byte, p *MasterParams, sets *AdaptationSets) []byte {
	var groupAudio *Track
	if len(sets.Audio) > 0 && len(sets.Muxed)+len(sets.Video)+len(sets.Audio)+len(sets.Subtitle) > 1 {
		groupAudio = sets.Audio[0][0]
	}
	return appendVariants(out, p, sets, groupAudio)
}

// appendVariants ports m3u8_builder_write_variants
// (vod/hls/m3u8_builder.c:1080-1216).
func appendVariants(out []byte, p *MasterParams, sets *AdaptationSets, groupAudio *Track) []byte {
	if len(sets.Muxed) > 0 {
		for _, row := range sets.Muxed {
			tracks := []*Track{row.Video, row.Audio, nil}
			out = appendStreamInf(out, p, sets, tracks, groupAudio)
			out = AppendIndexURL(out, p.Conf.IndexPrefix, tracks, p.HasMultiSequences, p.BaseURL, p.MediaURI)
			out = append(out, '\n')
		}
	} else if len(sets.Video) > 0 {
		for _, g := range sets.Video {
			for _, v := range g {
				tracks := []*Track{v}
				out = appendStreamInf(out, p, sets, tracks, groupAudio)
				out = AppendIndexURL(out, p.Conf.IndexPrefix, tracks, p.HasMultiSequences, p.BaseURL, p.MediaURI)
				out = append(out, '\n')
			}
		}
	} else {
		for _, g := range sets.Audio {
			for _, a := range g {
				tracks := []*Track{a}
				out = appendStreamInf(out, p, sets, tracks, groupAudio)
				out = AppendIndexURL(out, p.Conf.IndexPrefix, tracks, p.HasMultiSequences, p.BaseURL, p.MediaURI)
				out = append(out, '\n')
			}
		}
	}
	out = append(out, '\n')
	return out
}

// trackAt returns the row's track for a media type, mirroring the C's
// tracks[MEDIA_TYPE_*] array indexing.
func trackAt(tracks []*Track, mt media.MediaType) *Track {
	for _, t := range tracks {
		if t != nil && t.MediaType == mt {
			return t
		}
	}
	return nil
}

// appendStreamInf writes one #EXT-X-STREAM-INF line.
func appendStreamInf(out []byte, p *MasterParams, sets *AdaptationSets, tracks []*Track, groupAudio *Track) []byte {
	video := trackAt(tracks, media.MediaTypeVideo)
	var audio *Track
	if video != nil {
		if groupAudio != nil {
			audio = groupAudio
		} else {
			audio = trackAt(tracks, media.MediaTypeAudio)
		}
	} else {
		if groupAudio != nil {
			audio = groupAudio
		} else {
			audio = trackAt(tracks, media.MediaTypeAudio)
		}
	}

	if video != nil {
		bitrate := video.Bitrate
		avg := video.AvgBitrate
		if audio != nil {
			bitrate += audio.Bitrate
			if avg != 0 {
				avg += audio.AvgBitrate
			}
		}
		if video.BandwidthOverride != 0 {
			// A transcoded variant advertises the encoder's cap (audio
			// included and TS overhead applied by the caller), not the sum of
			// the source tracks; there is no meaningful average either.
			bitrate = uint32(video.BandwidthOverride)
			avg = 0
		}
		out = append(out, "#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH="...)
		out = strconv.AppendUint(out, uint64(bitrate), 10)
		out = append(out, ",RESOLUTION="...)
		out = strconv.AppendUint(out, uint64(video.Width), 10)
		out = append(out, 'x')
		out = strconv.AppendUint(out, uint64(video.Height), 10)
		out = append(out, ",FRAME-RATE="...)
		out = append(out, frameRate(video)...)
		out = append(out, ",CODECS=\""...)
		if video.CodecsOverride != "" {
			out = append(out, video.CodecsOverride...)
		} else {
			out = append(out, video.CodecName...)
			if audio != nil {
				out = append(out, ',')
				out = append(out, audio.CodecName...)
			}
		}
		out = append(out, '"')
		if avg != 0 {
			out = append(out, ",AVERAGE-BANDWIDTH="...)
			out = strconv.AppendUint(out, uint64(avg), 10)
		}
		out = appendVideoRange(out, video)
	} else {
		out = append(out, "#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH="...)
		out = strconv.AppendUint(out, uint64(audio.Bitrate), 10)
		out = append(out, ",CODECS=\""...)
		out = append(out, audio.CodecName...)
		out = append(out, '"')
		if audio.AvgBitrate != 0 {
			out = append(out, ",AVERAGE-BANDWIDTH="...)
			out = strconv.AppendUint(out, uint64(audio.AvgBitrate), 10)
		}
	}

	if len(sets.Audio) > 0 && sets.TotalCount() > 1 {
		out = append(out, ",AUDIO=\""...)
		out = append(out, "audio"...)
		out = strconv.AppendUint(out, uint64(uint32(groupAudio.CodecID)-uint32(media.CodecAAC)), 10)
		out = append(out, '"')
	}
	if len(sets.Subtitle) > 0 {
		out = append(out, ",SUBTITLES=\"subs\""...)
	}
	if p.ClosedCaptionsSet && len(p.ClosedCaptions) > 0 {
		out = append(out, ",CLOSED-CAPTIONS=\"cc0\""...)
	} else if p.ClosedCaptionsSet {
		out = append(out, ",CLOSED-CAPTIONS=NONE"...)
	}
	out = append(out, '\n')
	return out
}

// frameRate ports the FRAME-RATE formatting in m3u8_builder_write_variants
// (vod/hls/m3u8_builder.c:1144-1150): timescale/min_frame_duration as
// %u.%03u — integer math, no floats.
func frameRate(video *Track) string {
	intPart := uint32(0)
	fracPart := uint32(0)
	if video.MinFrameDuration != 0 {
		intPart = video.Timescale / video.MinFrameDuration
		fracPart = uint32((uint64(video.Timescale)*1000)/uint64(video.MinFrameDuration)) % 1000
	}
	b := strconv.AppendUint(nil, uint64(intPart), 10)
	b = append(b, '.')
	b = append(b, byte('0'+fracPart/100), byte('0'+(fracPart/10)%10), byte('0'+fracPart%10))
	return string(b)
}

// appendVideoRange ports m3u8_builder_write_video_range
// (vod/hls/m3u8_builder.c:1056-1078).
func appendVideoRange(out []byte, video *Track) []byte {
	if video.IsDovi {
		return append(out, ",VIDEO-RANGE=PQ"...)
	}
	switch video.TransferChr {
	case 1:
		return append(out, ",VIDEO-RANGE=SDR"...)
	case 16:
		return append(out, ",VIDEO-RANGE=PQ"...)
	case 18:
		// Deliberate divergence from the reference, which labels HLG as PQ.
		return append(out, ",VIDEO-RANGE=HLG"...)
	}
	return out
}

// appendExtXMediaTags ports m3u8_builder_ext_x_media_tags_write
// (vod/hls/m3u8_builder.c:943-1054) for audio and subtitles.
func appendExtXMediaTags(out []byte, p *MasterParams, groups [][]*Track, mt media.MediaType) []byte {
	var typ, groupID string
	switch mt {
	case media.MediaTypeAudio:
		typ, groupID = "AUDIO", "audio"
	case media.MediaTypeSubtitle:
		typ, groupID = "SUBTITLES", "subs"
	default:
		return out
	}
	out = append(out, '\n')
	for gi, g := range groups {
		rep := g[0]
		label := rep.Label
		if label == "" {
			label = "default"
		}
		out = append(out, "#EXT-X-MEDIA:TYPE="...)
		out = append(out, typ...)
		out = append(out, ",GROUP-ID=\""...)
		out = append(out, groupID...)
		if mt == media.MediaTypeAudio {
			// Audio groups are split per codec: audio0, audio1, ...
			out = strconv.AppendUint(out, uint64(uint32(rep.CodecID)-uint32(media.CodecAAC)), 10)
		}
		out = append(out, "\",NAME=\""...)
		out = append(out, label...)
		out = append(out, "\","...)
		if rep.LangStr != "" {
			out = append(out, "LANGUAGE=\""...)
			out = append(out, rep.LangStr...)
			out = append(out, "\","...)
		}
		// The -da<N> token wins over both the container flag and the
		// first-group fallback: exactly the selected group is DEFAULT=YES.
		// A -dt<N> token is the subtitle counterpart. Without one, a subtitle
		// rendition defaults only when the container says so: subtitles are
		// off by default, so there is no first-group fallback (task B1b).
		defaultSet := rep.DefaultSet
		isDefault := rep.IsDefault
		autoselect := isDefault
		switch mt {
		case media.MediaTypeAudio:
			if p.DefaultAudio > 0 {
				defaultSet = true
				isDefault = false
				for _, t := range g {
					if t != nil && int(t.Index)+1 == p.DefaultAudio {
						isDefault = true
						break
					}
				}
			}
			if !defaultSet {
				// is_default < 0: the first set is default
				// (m3u8_builder.c:1017-1021)
				isDefault = gi == 0
			}
			autoselect = isDefault
		case media.MediaTypeSubtitle:
			if p.DefaultSubtitle > 0 {
				isDefault = false
				for _, t := range g {
					if t != nil && int(t.Index)+1 == p.DefaultSubtitle {
						isDefault = true
						break
					}
				}
			} else if !defaultSet {
				isDefault = false
			}
			autoselect = isDefault || rep.Forced
		}
		if autoselect {
			out = append(out, "AUTOSELECT=YES,"...)
		} else {
			out = append(out, "AUTOSELECT=NO,"...)
		}
		if isDefault {
			out = append(out, "DEFAULT=YES,"...)
		} else {
			out = append(out, "DEFAULT=NO,"...)
		}
		if mt == media.MediaTypeSubtitle && rep.Forced {
			out = append(out, "FORCED=YES,"...)
		}
		if mt == media.MediaTypeAudio {
			out = append(out, "CHANNELS=\""...)
			out = strconv.AppendUint(out, uint64(rep.Channels), 10)
			out = append(out, "\","...)
		}
		out = append(out, "URI=\""...)
		out = AppendIndexURL(out, p.Conf.IndexPrefix, []*Track{rep}, p.HasMultiSequences, p.BaseURL, p.MediaURI)
		out = append(out, "\"\n"...)
	}
	out = append(out, '\n')
	return out
}

// appendClosedCaptions ports m3u8_builder_closed_captions_write
// (vod/hls/m3u8_builder.c:851-896).
func appendClosedCaptions(out []byte, ccs []ClosedCaption) []byte {
	for i, cc := range ccs {
		out = append(out, "#EXT-X-MEDIA:TYPE=CLOSED-CAPTIONS,GROUP-ID=\"cc0\",NAME=\""...)
		out = append(out, cc.Label...)
		out = append(out, "\","...)
		if cc.Language != "" {
			out = append(out, "LANGUAGE=\""...)
			out = append(out, cc.Language...)
			out = append(out, "\","...)
		}
		isDefault := cc.IsDefault
		if !cc.DefaultSet {
			isDefault = i == 0
		}
		if isDefault {
			out = append(out, "AUTOSELECT=YES,DEFAULT=YES,"...)
		} else {
			out = append(out, "AUTOSELECT=NO,DEFAULT=NO,"...)
		}
		out = append(out, "INSTREAM-ID=\""...)
		out = append(out, cc.ID...)
		out = append(out, "\"\n"...)
	}
	out = append(out, '\n')
	return out
}

// appendIframeVariants ports m3u8_builder_write_iframe_variants
// (vod/hls/m3u8_builder.c:1218-1289): one #EXT-X-I-FRAME-STREAM-INF per
// video row with a non-zero key-frame bitrate. Non-AVC codecs are skipped
// under the auto container; the annexb-simulation support check
// (mp4_to_annexb_simulation_supported) is a TS-muxer concern (W11) —
// avc1 sources, the only ones that reach this gate, always pass it.
func appendIframeVariants(out []byte, p *MasterParams, sets *AdaptationSets) []byte {
	if len(sets.Muxed) > 0 {
		for _, row := range sets.Muxed {
			out = appendIframeRow(out, p, row.Video, row.Audio)
		}
		return out
	}
	for _, g := range sets.Video {
		for _, v := range g {
			out = appendIframeRow(out, p, v, nil)
		}
	}
	return out
}

func appendIframeRow(out []byte, p *MasterParams, video, audio *Track) []byte {
	if video == nil {
		return out
	}
	if p.Conf.Container == ContainerAuto && video.CodecID != media.CodecAVC {
		return out
	}
	if video.KeyFrameBitrate == 0 {
		return out
	}
	out = append(out, "#EXT-X-I-FRAME-STREAM-INF:BANDWIDTH="...)
	out = strconv.AppendUint(out, uint64(video.KeyFrameBitrate), 10)
	out = append(out, ",RESOLUTION="...)
	out = strconv.AppendUint(out, uint64(video.Width), 10)
	out = append(out, 'x')
	out = strconv.AppendUint(out, uint64(video.Height), 10)
	out = append(out, ",CODECS=\""...)
	out = append(out, video.CodecName...)
	out = append(out, "\",URI=\""...)
	out = AppendIndexURL(out, p.Conf.IframesPrefix, []*Track{video, audio, nil}, p.HasMultiSequences, p.BaseURL, p.MediaURI)
	out = append(out, '"')
	out = appendVideoRange(out, video)
	out = append(out, '\n')
	return out
}
