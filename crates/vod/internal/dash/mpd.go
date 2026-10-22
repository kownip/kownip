// Package dash renders DASH MPD manifests.
//
// This file ports the manifest half of vod/dash/dash_packager.c (1935 lines).
// The fragment-writer half (dash_packager_build_fragment_header and the sidx
// atoms) belongs to a different workstream and lives in fragment.go, which
// this package intentionally does not create.
//
// The writer is a pure text renderer. Its inputs are expected to have gone
// through the host's timescale normalisation first
// (ngx_http_vod_update_timescale, ngx_http_vod_module.c:2676): every track's
// timescale, durations and min_frame_duration are already in the request
// timescale (DASH_TIMESCALE, 90000) before BuildMPD runs. The writer itself
// never rescales track values, except the SegmentTimeline `d` values, which
// are rescaled from the segment-durations timescale to milliseconds, exactly
// like the C (dash_packager.c:506).
package dash

import (
	"fmt"
	"strconv"
	"strings"
	"time"

	"github.com/kownip/vod/internal/codec"
	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/segment"
)

// ManifestFormat ports the FORMAT_* enum (vod/dash/dash_packager.h:13-17).
// The numeric order is part of the config contract
// (ngx_http_vod_dash.c:22-27: segmentlist/segmenttemplate/segmenttimeline).
type ManifestFormat uint32

const (
	FormatSegmentList     ManifestFormat = iota // FORMAT_SEGMENT_LIST
	FormatSegmentTimeline                       // FORMAT_SEGMENT_TIMELINE
	FormatSegmentTemplate                       // FORMAT_SEGMENT_TEMPLATE
)

// SubtitleFormat ports SUBTITLE_FORMAT_* (vod/dash/dash_packager.h:19-22).
type SubtitleFormat uint32

const (
	SubtitleWebVTT  SubtitleFormat = iota // SUBTITLE_FORMAT_WEBVTT
	SubtitleSMPTETT                       // SUBTITLE_FORMAT_SMPTE_TT
)

// Defaults transcribed from ngx_http_vod_dash_merge_loc_conf
// (ngx_http_vod_dash.c:552-566).
const (
	DefaultProfiles                  = "urn:mpeg:dash:profile:isoff-main:2011"
	DefaultInitPrefix                = "init"
	DefaultFragmentPrefix            = "fragment"
	DefaultSubtitlePrefix            = "sub"
	DefaultDuplicateBitrateThreshold = 4096
)

// Config ports dash_manifest_config_t (vod/dash/dash_packager.h:36-46).
type Config struct {
	Profiles                  string
	InitPrefix                string
	FragmentPrefix            string
	SubtitlePrefix            string
	Format                    ManifestFormat
	SubtitleFormat            SubtitleFormat
	DuplicateBitrateThreshold uint32
	UseBaseURLTag             bool
}

// DefaultConfig returns the reference's merged defaults
// (ngx_http_vod_dash.c:555-564).
func DefaultConfig() Config {
	return Config{
		Profiles:                  DefaultProfiles,
		InitPrefix:                DefaultInitPrefix,
		FragmentPrefix:            DefaultFragmentPrefix,
		SubtitlePrefix:            DefaultSubtitlePrefix,
		Format:                    FormatSegmentTimeline,
		SubtitleFormat:            SubtitleWebVTT,
		DuplicateBitrateThreshold: DefaultDuplicateBitrateThreshold,
	}
}

// codecInfo ports one row of dash_codecs[] (vod/dash/dash_packager.c:283-303):
// the mime type and file extensions per codec. Codecs the table leaves empty
// (VolumeMap) are not servable over DASH.
type codecInfo struct {
	mimeType string
	initExt  string
	fragExt  string
}

// port of dash_codecs[] (vod/dash/dash_packager.c:283-303).
//
// FLAC is audio/mp4: ISO/IEC 14496-3 carries it in a fLaC sample entry with a
// dfLa box, which the shared MP4 writer already synthesises for the HLS fMP4
// path (internal/mp4/stsd_synth.go). The DASH mask used to drop the track
// before the writer ever saw it (backlog G2); now both halves agree.
func codecInfoFor(c media.CodecID) codecInfo {
	switch c {
	case media.CodecAVC, media.CodecHEVC:
		return codecInfo{"video/mp4", "mp4", "m4s"}
	case media.CodecVP8, media.CodecVP9, media.CodecAV1:
		return codecInfo{"video/webm", "webm", "webm"}
	case media.CodecAAC, media.CodecAC3, media.CodecEAC3, media.CodecMP3, media.CodecDTS, media.CodecFLAC:
		return codecInfo{"audio/mp4", "mp4", "m4s"}
	case media.CodecVorbis, media.CodecOpus:
		return codecInfo{"audio/webm", "webm", "webm"}
	case media.CodecWebVTT:
		return codecInfo{"application/mp4", "mp4", "ttml"}
	}
	return codecInfo{}
}

// dashCodecName is the MPD codecs attribute for one representation. It is the
// RFC 6381 name the demuxer computed (media.MediaInfo.CodecName), except for
// FLAC: the reference's DASH writer names it "flac" (its own codec table),
// while the HLS CODECS attribute keeps "fLaC" (measured against the reference
// golden, tests/goldens/ffmpeg/avc_flac.mkv/dash.json). Emitting "fLaC" in an
// audio/mp4 Representation would also be a different (HLS) spelling.
func dashCodecName(info *media.MediaInfo) string {
	if info.CodecID == media.CodecFLAC {
		return "flac"
	}
	return info.CodecName
}

// Track is one filtered track feeding the MPD writer.
//
// Info carries the media_info_t fields the writer reads (media type, codec,
// codec name, bitrate, min_frame_duration, dimensions, sample rate, channel
// layout, language label). The host must have rescaled the track to the
// request timescale first (ngx_http_vod_update_track_timescale,
// ngx_http_vod_module.c:2676): Info.Timescale is the request timescale and
// Info.MinFrameDuration is in its units.
type Track struct {
	Info media.MediaInfo
	// Index is the track index within its media type (media_track_t.index).
	Index uint32 // SequenceIndex is file_info.source.sequence.index, used for the `f<N>-`
	// track-spec prefix on multi-sequence assets.
	SequenceIndex uint32
	// FileURI is file_info.uri: when non-empty, SegmentList responses address
	// this track under baseURL+FileURI instead of baseURL+set URI
	// (dash_packager_get_segment_list_base_url, dash_packager.c:543).
	FileURI string
	// RFC5646Lang is lang_get_rfc_5646_name(tags.language), used only for the
	// WebVTT representation id (`textstream_<lang>_<n>`).
	RFC5646Lang string
	// SubtitleToken is the "t<N>" track spec of an embedded subtitle track
	// (task B1b), making its whole-file URL `sub-t2.vtt`. It is empty for a
	// side-file .vtt asset, which keeps the reference's un-tokened `sub-.vtt`
	// (pinned by snapshots).
	SubtitleToken string
	// Frames is the track's frame table, used only for accurate segment
	// durations (media_track_t.frames).
	Frames []media.Frame
	// TotalFramesDuration is Σ frame durations in Info.Timescale units
	// (media_track_t.total_frames_duration).
	TotalFramesDuration uint64
}

// Input is the writer's view of media_set_t: the fields
// dash_packager_build_mpd reads. Clips holds the filtered tracks per clip
// (media_set.filtered_tracks, clip_count x total_track_count); a single-file
// asset has exactly one row.
type Input struct {
	Type             media.MediaSetType
	Timing           media.ClipTiming
	UseDiscontinuity bool
	// InitialClipIndex mirrors media_set.initial_clip_index; set to
	// segment.InvalidClipIndex when the set carries none
	// (INVALID_CLIP_INDEX, vod/media_set.h:14).
	InitialClipIndex uint32
	// InitialSegmentIndex mirrors media_set.initial_segment_index.
	InitialSegmentIndex uint32
	// InitialSegmentClipRelativeIndex mirrors
	// media_set.initial_segment_clip_relative_index.
	InitialSegmentClipRelativeIndex uint32
	// HasMultiSequences mirrors media_set.has_multi_sequences.
	HasMultiSequences bool
	// URI mirrors media_set.uri, used for the SegmentList base URL.
	URI   string
	Clips [][]Track
	// MaxSegmentDuration is segmenter_conf.max_segment_duration
	// (minBufferTime). Read from segConf in BuildMPD.
	// Now supplies the wall-clock for live (dynamic) manifests; the zero
	// value means time.Now in UTC (vod_time, vod/common.h:199-201).
	Now time.Time
	// AudioFilteringNeeded selects the accurate-durations fallback the C
	// applies when the main track is audio and audio filtering is on.
	AudioFilteringNeeded bool
	// DefaultAudioTrack is the position in Clips[0] of the audio track that
	// must lead the audio AdaptationSets (the -da<N> token); -1 means none.
	// DASH has no DEFAULT flag, so position is the only way to express it.
	DefaultAudioTrack int
	// DefaultSubtitleTrack is the position in Clips[0] of the subtitle track
	// that must lead the text AdaptationSets (the -dt<N> token); -1 means
	// none. Like DefaultAudioTrack, the sets keep their ids.
	DefaultSubtitleTrack int
}

// InvalidClipIndex mirrors INVALID_CLIP_INDEX (vod/media_set.h:14).
const InvalidClipIndex = segment.InvalidClipIndex

// InvalidSequenceIndex mirrors INVALID_SEQUENCE_INDEX (vod/media_set.h:11).
const InvalidSequenceIndex = ^uint32(0)

// adaptationSet ports adaptation_set_t (vod/manifest_utils.h:29-35): a group
// of same-type tracks sharing one addressing strategy. tracks holds indexes
// into the clip-0 track row, in filtered order. id is the AdaptationSet id
// assigned before any -da reordering, so moving a set keeps its id.
type adaptationSet struct {
	mediaType media.MediaType
	tracks    []int
	id        uint32
}

// BuildMPD ports dash_packager_build_mpd (vod/dash/dash_packager.c:1280).
//
// baseURL is the manifest base URL (empty for relative URLs). segConf is the
// segmenter config: its segment duration feeds the fixed SegmentTemplate and
// SegmentList `duration`, its max segment duration feeds minBufferTime, and
// its durations mode selects estimate vs accurate segment timelines.
func BuildMPD(cfg Config, segConf *segment.Conf, baseURL string, in Input) (string, error) {
	if len(in.Clips) == 0 {
		return "", fmt.Errorf("dash: no clips")
	}
	for _, c := range in.Clips {
		if len(c) != len(in.Clips[0]) {
			return "", fmt.Errorf("dash: ragged clips")
		}
	}

	// remove redundant tracks (dash_packager_remove_redundant_tracks,
	// dash_packager.c:1177)
	clips := removeRedundantTracks(cfg.DuplicateBitrateThreshold, in.Clips)

	// get the adaptation sets (manifest_utils_get_adaptation_sets with
	// ADAPTATION_SETS_FLAG_MULTI_CODEC, dash_packager.c:1320)
	sets := groupAdaptationSets(clips[0])
	// AdaptationSet ids are assigned in manifest order. The -da reordering
	// below moves a set without renumbering it, so an id always names the same
	// content across selections.
	for i := range sets {
		sets[i].id = uint32(i + 1)
	}
	if in.DefaultAudioTrack >= 0 {
		sets = moveDefaultAudioFirst(sets, in.DefaultAudioTrack)
	}
	if in.DefaultSubtitleTrack >= 0 {
		sets = moveDefaultSubtitleFirst(sets, in.DefaultSubtitleTrack)
	}

	// get segment durations and count for each media type
	// (dash_packager.c:1330-1349). A WebVTT subtitle set is a whole-file
	// Representation with no SegmentTemplate, so it needs no durations (and a
	// subtitle track's own extent must never drive the timeline); the
	// SMPTE-TT form does use one and keeps them.
	durs := [media.MediaTypeCount]*segment.SegmentDurations{}
	counts := trackCounts(clips[0])
	for mt := media.MediaType(0); mt < media.MediaTypeCount; mt++ {
		if counts[mt] == 0 ||
			(mt == media.MediaTypeSubtitle && cfg.SubtitleFormat != SubtitleSMPTETT) {
			continue
		}
		d, err := durationsForType(segConf, in, clips, mt)
		if err != nil {
			return "", err
		}
		durs[mt] = d
	}

	var b strings.Builder
	now := in.Now
	if now.IsZero() {
		now = time.Now().UTC()
	} else {
		now = now.UTC()
	}

	// print the manifest header
	switch in.Type {
	case media.MediaSetLive:
		mt := media.MediaTypeVideo
		if counts[media.MediaTypeVideo] == 0 {
			mt = media.MediaTypeAudio
		}
		writeLiveHeader(&b, cfg, segConf, durs[mt], in, now)
	default: // MEDIA_SET_VOD
		// port of VOD_DASH_MANIFEST_HEADER_VOD (dash_packager.c:12-21)
		fmt.Fprintf(&b, "<?xml version=\"1.0\"?>\n"+
			"<MPD\n"+
			"    xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"\n"+
			"    xmlns=\"urn:mpeg:dash:schema:mpd:2011\"\n"+
			"    xsi:schemaLocation=\"urn:mpeg:dash:schema:mpd:2011 http://standards.iso.org/ittf/PubliclyAvailableStandards/MPEG-DASH_schema_files/DASH-MPD.xsd\"\n"+
			"    type=\"static\"\n"+
			"    mediaPresentationDuration=\"PT%d.%03dS\"\n"+
			"    minBufferTime=\"PT%dS\"\n"+
			"    profiles=\"%s\">\n",
			in.Timing.TotalDuration/1000, in.Timing.TotalDuration%1000,
			segConf.MaxSegmentDuration/1000,
			cfg.Profiles)
	}

	// get the base url (dash_packager.c:1351-1369): with use_base_url_tag the
	// templates carry no base and a <BaseURL> element is emitted instead
	tplBase := baseURL
	if cfg.UseBaseURLTag && baseURL != "" {
		fmt.Fprintf(&b, "  <BaseURL>%s</BaseURL>\n", baseURL)
		tplBase = ""
	}

	periodCount := 1
	if in.UseDiscontinuity {
		periodCount = len(in.Timing.Durations)
	}

	var segmentBaseTime uint64
	if in.Timing.SegmentBaseTime != media.SegmentBaseTimeRelative {
		segmentBaseTime = in.Timing.SegmentBaseTime
	}
	var clipStartTime uint64
	if in.UseDiscontinuity {
		clipStartTime = firstTime(in.Timing)
	} else {
		clipStartTime = segmentBaseTime
	}

	// duration-item cursors, one per adaptation set, each starting at its
	// type's first item (dash_packager.c:1527-1532)
	cursors := make([]int, len(sets))

	// Note: maxWidth/maxHeight/maxFrameRate accumulate across adaptation sets
	// without reset (dash_packager_write_mpd_period, dash_packager.c:734-736
	// declares them once outside the set loop). That is the reference's
	// behaviour and is preserved here; it is only observable with several
	// video adaptation sets (multi-codec).
	acc := accum{}
	ctx := periodCtx{
		cfg:     cfg,
		segConf: segConf,
		base:    tplBase,
		setURI:  in.URI,
		in:      in,
		clips:   clips,
		sets:    sets,
		durs:    durs,
		cursors: cursors,
		acc:     &acc,
	}

	for clip := 0; clip < periodCount; clip++ {
		if err := writePeriod(&b, &ctx, clip, clipStartTime, segmentBaseTime); err != nil {
			return "", err
		}
		if clip+1 < len(in.Timing.Durations) {
			clipStartTime = in.Timing.Times[clip+1]
		}
	}

	// port of VOD_DASH_MANIFEST_FOOTER (dash_packager.c:195-196)
	b.WriteString("</MPD>\n")
	return b.String(), nil
}

// firstTime ports the original_first_time/first_time selection for the
// initial clip_start_time (dash_packager.c:1544-1551). ClipTiming carries
// OriginalFirstTime only when the reference's original_times array exists;
// for plain single-file sets both are FirstTime.
func firstTime(t media.ClipTiming) uint64 {
	if t.OriginalFirstTime != 0 {
		return t.OriginalFirstTime
	}
	return t.FirstTime
}

// trackCounts counts surviving (non-removed) tracks per media type in the
// clip-0 row.
func trackCounts(tracks []Track) (counts [media.MediaTypeCount]uint32) {
	for _, t := range tracks {
		mt := t.Info.MediaType
		if mt < media.MediaTypeCount {
			counts[mt]++
		}
	}
	return counts
}

// removeRedundantTracks ports dash_packager_remove_redundant_tracks
// (vod/dash/dash_packager.c:1177-1230). A track is redundant when another
// same-type track has a bitrate within threshold, the same codec name and
// (video) the same dimensions or (audio/subtitle) a matching-or-absent
// language label. Of a redundant pair, the track without a label is dropped
// so a language is never lost. Removal marks the track MEDIA_TYPE_NONE in
// every clip (indexes stay stable across clips); the mark is what grouping
// and rendering skip.
func removeRedundantTracks(threshold uint32, clips [][]Track) [][]Track {
	out := make([][]Track, len(clips))
	for i, c := range clips {
		out[i] = append([]Track(nil), c...)
	}
	if len(out) == 0 {
		return out
	}
	stride := len(out[0])
	for i := 1; i < stride; i++ {
		for j := 0; j < i; j++ {
			if out[0][i].Info.MediaType != out[0][j].Info.MediaType {
				continue
			}
			if out[0][i].Info.MediaType >= media.MediaTypeCount {
				continue
			}
			if !compareTracks(threshold, &out[0][i].Info, &out[0][j].Info) {
				continue
			}
			// prefer to remove a track that doesn't have a label, so that
			// we won't lose a language in case of multi language manifest
			remove := i
			if out[0][i].Info.Tags.Label != "" && out[0][j].Info.Tags.Label == "" {
				remove = j
			}
			for c := range out {
				if remove < len(out[c]) {
					out[c][remove].Info.MediaType = media.MediaTypeNone
				}
			}
			if remove == i {
				break
			}
		}
	}
	return out
}

// compareTracks ports dash_packager_compare_tracks
// (vod/dash/dash_packager.c:306-335).
func compareTracks(threshold uint32, a, b *media.MediaInfo) bool {
	if a.Bitrate == 0 || b.Bitrate == 0 ||
		a.Bitrate+threshold <= b.Bitrate ||
		b.Bitrate+threshold <= a.Bitrate {
		return false
	}
	if a.CodecName != b.CodecName {
		return false
	}
	if a.MediaType == media.MediaTypeVideo {
		var aw, ah, bw, bh uint16
		if a.Video != nil {
			aw, ah = a.Video.Width, a.Video.Height
		}
		if b.Video != nil {
			bw, bh = b.Video.Width, b.Video.Height
		}
		return aw == bw && ah == bh
	}
	if a.Tags.Label == "" || b.Tags.Label == "" {
		return true
	}
	return a.Tags.Label == b.Tags.Label
}

// groupAdaptationSets ports the DASH path of manifest_utils_get_adaptation_sets
// (vod/manifest_utils.c:924-1080) with flags ADAPTATION_SETS_FLAG_MULTI_CODEC:
// no muxed set, groups ordered video, audio, subtitle, first-seen order
// within a type.
//
// Group keys (track_group_key_init, manifest_utils.c:404-456): video groups
// split per codec, audio groups split per codec and, only when the set is
// multi-audio (two different non-empty labels), per label; subtitle groups
// split per label and a subtitle without a label is dropped. A subtitle that
// matches an existing group is dropped as well (track_group_add_track
// returns early for subtitles, manifest_utils.c:623-651) — only the first
// track per label survives.
func groupAdaptationSets(tracks []Track) []adaptationSet {
	multiAudio := false
	var firstLabel *string
	for _, t := range tracks {
		if t.Info.MediaType != media.MediaTypeAudio || t.Info.Tags.Label == "" {
			continue
		}
		if firstLabel == nil {
			l := t.Info.Tags.Label
			firstLabel = &l
		} else if t.Info.Tags.Label != *firstLabel {
			multiAudio = true
			break
		}
	}

	type key struct {
		codec media.CodecID
		label string
	}
	var sets []adaptationSet
	indexOf := map[media.MediaType]map[key]int{}
	for i, t := range tracks {
		mt := t.Info.MediaType
		if mt >= media.MediaTypeCount {
			continue
		}
		var k key
		switch mt {
		case media.MediaTypeVideo:
			k = key{codec: t.Info.CodecID}
		case media.MediaTypeAudio:
			k = key{codec: t.Info.CodecID}
			if multiAudio {
				k.label = t.Info.Tags.Label
			}
		case media.MediaTypeSubtitle:
			if t.Info.Tags.Label == "" {
				continue
			}
			k = key{label: t.Info.Tags.Label}
		}
		m := indexOf[mt]
		if m == nil {
			m = map[key]int{}
			indexOf[mt] = m
		}
		if si, ok := m[k]; ok {
			// port of track_group_add_track (manifest_utils.c:623-651):
			// subtitles never join an existing group (the track is
			// dropped); audio/video append.
			if mt == media.MediaTypeSubtitle {
				continue
			}
			sets[si].tracks = append(sets[si].tracks, i)
			continue
		}
		m[k] = len(sets)
		sets = append(sets, adaptationSet{mediaType: mt, tracks: []int{i}})
	}
	// order video, audio, subtitle groups (track_groups_to_adaptation_sets
	// is called per media type in order, manifest_utils.c:1053-1064)
	ordered := sets[:0:0]
	for mt := media.MediaType(0); mt < media.MediaTypeCount; mt++ {
		for _, s := range sets {
			if s.mediaType == mt {
				ordered = append(ordered, s)
			}
		}
	}
	return ordered
}

// moveDefaultAudioFirst moves the audio AdaptationSet that holds the given
// clip-0 track position to the first audio position. Everything else keeps
// its relative order, and the sets keep the ids they were assigned before the
// move (DASH has no DEFAULT attribute, so position is the whole selection).
func moveDefaultAudioFirst(sets []adaptationSet, track int) []adaptationSet {
	audioFirst, move := -1, -1
	for i, s := range sets {
		if s.mediaType != media.MediaTypeAudio {
			continue
		}
		if audioFirst < 0 {
			audioFirst = i
		}
		for _, ti := range s.tracks {
			if ti == track {
				move = i
				break
			}
		}
		if move >= 0 {
			break
		}
	}
	if move < 0 || move == audioFirst {
		return sets
	}
	moved := sets[move]
	out := make([]adaptationSet, 0, len(sets))
	for i, s := range sets {
		if i == audioFirst {
			out = append(out, moved)
		}
		if i == move {
			continue
		}
		out = append(out, s)
	}
	return out
}

// moveDefaultSubtitleFirst moves the text AdaptationSet that holds the given
// clip-0 track position to the first text position (the -dt<N> token, task
// B1b). The other sets keep their order and ids; non-text sets are untouched.
func moveDefaultSubtitleFirst(sets []adaptationSet, track int) []adaptationSet {
	subFirst, move := -1, -1
	for i, s := range sets {
		if s.mediaType != media.MediaTypeSubtitle {
			continue
		}
		if subFirst < 0 {
			subFirst = i
		}
		for _, ti := range s.tracks {
			if ti == track {
				move = i
				break
			}
		}
		if move >= 0 {
			break
		}
	}
	if move < 0 || move == subFirst {
		return sets
	}
	moved := sets[move]
	out := make([]adaptationSet, 0, len(sets))
	for i, s := range sets {
		if i == subFirst {
			out = append(out, moved)
		}
		if i == move {
			continue
		}
		out = append(out, s)
	}
	return out
}

// durationsForType computes one media type's segment durations, mirroring the
// get_segment_durations call in dash_packager_build_mpd
// (dash_packager.c:1331-1349): accurate mode when configured (falling back to
// estimate exactly where the C does), otherwise estimate. With no clip
// timeline the estimate totals come from the tracks themselves
// (segmenter_get_total_duration, vod/segmenter.c:1558).
func durationsForType(segConf *segment.Conf, in Input, clips [][]Track, mt media.MediaType) (*segment.SegmentDurations, error) {
	timingPresent := len(in.Timing.Durations) > 0
	if segConf.DurationsMode == segment.DurationsAccurate {
		var seq []segment.AccurateTrack
		for _, t := range clips[0] {
			if t.Info.MediaType >= media.MediaTypeCount {
				continue
			}
			seq = append(seq, segment.AccurateTrack{
				MediaType:      t.Info.MediaType,
				Timescale:      t.Info.Timescale,
				DurationMillis: t.Info.DurationMillis,
				Duration:       t.TotalFramesDuration,
				Frames:         t.Frames,
			})
		}
		d, err := segment.AccurateSegmentDurations(segConf, [][]segment.AccurateTrack{seq}, mt, timingPresent, in.AudioFilteringNeeded)
		if err == nil {
			return d, nil
		}
		if err != segment.ErrFallbackEstimate {
			return nil, err
		}
	}
	var single uint64
	if !timingPresent {
		single = typeTotalDuration(segConf, clips[0], mt)
	}
	return segment.EstimateForSet(segConf, in.Timing, in.UseDiscontinuity, in.InitialSegmentIndex, segment.SequenceInfo{}, single)
}

// typeTotalDuration ports the single-sequence slice of
// segmenter_get_total_duration (vod/segmenter.c:1558-1650) for one media
// type: the max (default) or min track duration in milliseconds.
// trackDurationMillis is the duration used for a single track's segment
// accounting. It is the container-declared duration, with one deliberate
// correction (PLAN.md deviation D8):
//
//	the declared duration can be LONGER than the frames the track has. A
//	Matroska source declares one duration for the whole file and assigns it to
//	every track, so a 12.000 s video track is declared 12.021 s. Using that
//	value makes the MPD advertise a segment the representation cannot serve:
//	fragment-4-v1-x3.m4s returns 404, on the reference exactly as on us.
//
// The frame extent is preferred only when it is known and strictly shorter, so
// behaviour cannot change for a source whose declared duration agrees with its
// frames (every MP4 fixture) and cannot shrink a partially-parsed track's
// manifest. Measured: avc_aac.mkv video declared 12021 / extent 12000,
// avc_aac.mp4 video declared 12000 / extent 12000 (unchanged).
func trackDurationMillis(t Track) uint64 {
	d := uint64(t.Info.DurationMillis)
	if t.Info.Timescale > 0 {
		if e := media.RescaleTime(t.TotalFramesDuration, t.Info.Timescale, 1000); e > 0 && e < d {
			return e
		}
	}
	return d
}

func typeTotalDuration(segConf *segment.Conf, tracks []Track, mt media.MediaType) uint64 {
	var result uint64
	for _, t := range tracks {
		if t.Info.MediaType != mt {
			continue
		}
		d := trackDurationMillis(t)
		if segConf.ManifestDurationPolicy == segment.DurationMin {
			if d > 0 && (result == 0 || d < result) {
				result = d
			}
			continue
		}
		if d > result {
			result = d
		}
	}
	return result
}

// trackSpec ports dash_packager_get_track_spec
// (vod/dash/dash_packager.c:354-383): `[f<N>-]v/a<N>-x3`. The `-x3` suffix is
// marked `TODO: remove after deployment` in the source and kept here for URL
// compatibility. Subtitle tracks yield an empty spec (the C switch has no
// subtitle case).
func trackSpec(hasMultiSeq bool, sequenceIndex, trackIndex uint32, mt media.MediaType) string {
	var b strings.Builder
	if hasMultiSeq && sequenceIndex != InvalidSequenceIndex {
		fmt.Fprintf(&b, "f%d-", sequenceIndex+1)
	}
	switch mt {
	case media.MediaTypeVideo:
		fmt.Fprintf(&b, "v%d-x3", trackIndex+1)
	case media.MediaTypeAudio:
		fmt.Fprintf(&b, "a%d-x3", trackIndex+1)
	}
	return b.String()
}

// clipSpec ports dash_packager_get_clip_spec (vod/dash/dash_packager.c:337):
// `c<N>-` in discontinuity mode with a known initial clip, else empty.
func clipSpec(useDiscontinuity bool, initialClipIndex uint32, clipIndex int) string {
	if useDiscontinuity && initialClipIndex != InvalidClipIndex {
		return "c" + strconv.FormatUint(uint64(initialClipIndex+uint32(clipIndex)+1), 10) + "-"
	}
	return ""
}

// gcd ports dash_packager_find_gcd (vod/dash/dash_packager.c:634-650) with
// the Euclidean algorithm (identical result, no subtraction loop).
func gcd(a, b uint32) uint32 {
	for b != 0 {
		a, b = b, a%b
	}
	return a
}

// frameRate ports dash_packager_write_frame_rate
// (vod/dash/dash_packager.c:652-672): GCD-reduce duration against 90000;
// a unit duration prints as a plain integer, else `timescale/duration`.
// Note the C would spin forever on a zero duration (subtraction gcd never
// terminates); demuxers guarantee nonzero and update_timescale clamps to a
// minimum of 1 (ngx_http_vod_module.c:2814-2820), so a zero here emits "0"
// instead of hanging.
func frameRate(minFrameDuration uint32) string {
	if minFrameDuration == 0 {
		return "0"
	}
	g := gcd(minFrameDuration, media.DASHTimescale)
	duration := minFrameDuration / g
	timescale := media.DASHTimescale / g
	if duration == 1 {
		return strconv.FormatUint(uint64(timescale), 10)
	}
	return strconv.FormatUint(uint64(timescale), 10) + "/" + strconv.FormatUint(uint64(duration), 10)
}

// eac3ChannelConfig ports dash_packager_get_eac3_channel_config
// (vod/dash/dash_packager.c:674-710): the channel-layout bitmask folded into
// 16 bits, printed lowercase hex (%uxD is ngx_sprintf hex).
func eac3ChannelConfig(layout uint64) uint32 {
	// port of channel_layout_map[] (dash_packager.c:677-694); the codec
	// constants match VOD_CH_* bit for bit (vod/media_format.h:86-119)
	m := [16]uint64{
		codec.ChFrontLeft,
		codec.ChFrontCenter,
		codec.ChFrontRight,
		codec.ChSideLeft,
		codec.ChSideRight,
		codec.ChFrontLeftOfCenter | codec.ChFrontRightOfCenter,
		codec.ChBackLeft | codec.ChBackRight,
		codec.ChBackCenter,
		codec.ChTopCenter,
		codec.ChSurroundDirectLeft | codec.ChSurroundDirectRight,
		codec.ChWideLeft | codec.ChWideRight,
		codec.ChTopFrontLeft | codec.ChTopFrontRight,
		codec.ChTopFrontCenter,
		codec.ChTopBackLeft | codec.ChTopBackRight,
		codec.ChLowFrequency2,
		codec.ChLowFrequency,
	}
	var result uint32
	for i, cur := range m {
		if layout&cur == cur {
			result |= 1 << (15 - i)
		}
	}
	return result
}

// dashLang ports the DASH emission half of the reference's language contract.
//
// Provenance (backlog A2b / deviation D12): the reference DASH writer prints
// tags.lang_str verbatim (dash_packager_write_mpd_period,
// dash_packager.c:861-869, 887-933) — it never defaults. The "und" the
// reference emits for Matroska sources comes from the MKV parser, which keeps
// the raw track language untouched (tags.lang_str = track.language,
// mkv_format.c:941; lang_parse("und") returns 0 but lang_str stays "und").
// The MP4 parser instead resolves through the language table at parse time,
// where "und" (row 0, never hashed) resolves to nothing and both lang_str
// and label stay empty (mp4_parser.c:531-541), so MP4 "und" tracks take the
// no-lang AdaptationSet header on both sides.
//
// Our engine funnels every non-subtitle track through resolveLanguage
// (internal/httpx/lang.go), which maps the MKV-kept "und" to "" while keeping
// the "und" label — so an MKV audio set reaches emission as ("", "und") and
// the header below would print lang="". Default the emitted lang back to
// "und" (ISO 639-2 "undetermined") whenever the resolved string is empty but
// the header is emitted at all. The header condition itself is unchanged, so
// a track with neither lang nor label (MP4 "und") still takes the no-lang
// header and every MP4 golden stays byte-identical.
func dashLang(langStr string) string {
	if langStr == "" {
		return "und"
	}
	return langStr
}

// periodCtx carries the per-manifest state threaded through the period loop
// (write_period_context_t, dash_packager.c:205-217, reduced to the MPD
// fields; fragment and extension parts are out of scope).
type periodCtx struct {
	cfg     Config
	segConf *segment.Conf
	base    string
	setURI  string
	in      Input
	clips   [][]Track
	sets    []adaptationSet
	durs    [media.MediaTypeCount]*segment.SegmentDurations
	cursors []int
	acc     *accum
	subID   uint32
	clip    int
}

// accum holds the maxWidth/maxHeight/maxFrameRate accumulators, which the C
// keeps across adaptation sets without reset (dash_packager.c:734-736).
type accum struct {
	maxWidth             uint32
	maxHeight            uint32
	maxFramerateDuration uint32
}

// clipTracks returns the clip's track row (dash_packager.c:805-806: indexes
// past the last clip reuse row 0).
func (c *periodCtx) clipTracks(clip int) []Track {
	if clip < len(c.clips) {
		return c.clips[clip]
	}
	return c.clips[0]
}

// writePeriod ports dash_packager_write_mpd_period
// (vod/dash/dash_packager.c:712-1081).
func writePeriod(b *strings.Builder, c *periodCtx, clip int, clipStartTime, segmentBaseTime uint64) error {
	in := c.in
	if in.UseDiscontinuity {
		clipDuration := uint64(0)
		if clip < len(in.Timing.Durations) {
			clipDuration = uint64(in.Timing.Durations[clip])
		}
		switch in.Type {
		case media.MediaSetLive:
			clipStartOffset := clipStartTime - segmentBaseTime
			clipID := in.InitialClipIndex + uint32(clip)
			if clip+1 < len(in.Timing.Durations) &&
				clip < len(in.Timing.Times) &&
				in.Timing.Times[clip]+uint64(in.Timing.Durations[clip]) != in.Timing.Times[clip+1] {
				// there is a gap after this clip, output start time and
				// duration (dash_packager.c:763-776)
				clipDuration += in.Timing.Times[clip] - clipStartTime
				fmt.Fprintf(b, "  <Period id=\"%d\" start=\"PT%d.%03dS\" duration=\"PT%d.%03dS\">\n",
					clipID, clipStartOffset/1000, clipStartOffset%1000,
					clipDuration/1000, clipDuration%1000)
			} else {
				// last clip / no gap, output only the start time
				fmt.Fprintf(b, "  <Period id=\"%d\" start=\"PT%d.%03dS\">\n",
					clipID, clipStartOffset/1000, clipStartOffset%1000)
			}
		default: // MEDIA_SET_VOD
			// port of VOD_DASH_MANIFEST_PERIOD_HEADER_DURATION
			// (dash_packager.c:47-48)
			fmt.Fprintf(b, "  <Period id=\"%d\" duration=\"PT%d.%03dS\">\n",
				in.InitialClipIndex+uint32(clip),
				clipDuration/1000, clipDuration%1000)
		}
	} else {
		switch in.Type {
		case media.MediaSetLive:
			// port of VOD_DASH_MANIFEST_PERIOD_HEADER_START_ZERO
			b.WriteString("  <Period id=\"0\" start=\"PT0S\">\n")
		default:
			// port of VOD_DASH_MANIFEST_PERIOD_HEADER
			b.WriteString("  <Period>\n")
		}
	}

	spec := clipSpec(in.UseDiscontinuity, in.InitialClipIndex, clip)
	tracks := c.clipTracks(clip)
	c.clip = clip

	for si, set := range c.sets {
		mt := set.mediaType
		switch mt {
		case media.MediaTypeVideo:
			for _, ti := range set.tracks {
				t := tracks[ti]
				if t.Info.Video != nil {
					if uint32(t.Info.Video.Width) > c.acc.maxWidth {
						c.acc.maxWidth = uint32(t.Info.Video.Width)
					}
					if uint32(t.Info.Video.Height) > c.acc.maxHeight {
						c.acc.maxHeight = uint32(t.Info.Video.Height)
					}
				}
				// taking the minimum, with the C's exact zero-sensitive
				// condition (dash_packager.c:836-840)
				if c.acc.maxFramerateDuration == 0 ||
					c.acc.maxFramerateDuration > t.Info.MinFrameDuration {
					c.acc.maxFramerateDuration = t.Info.MinFrameDuration
				}
			}
			// port of VOD_DASH_MANIFEST_ADAPTATION_HEADER_VIDEO
			// (dash_packager.c:59-65)
			fmt.Fprintf(b, "    <AdaptationSet\n"+
				"        id=\"%d\"\n"+
				"        segmentAlignment=\"true\"\n"+
				"        maxWidth=\"%d\"\n"+
				"        maxHeight=\"%d\"\n"+
				"        maxFrameRate=\"%s\">\n",
				set.id, c.acc.maxWidth, c.acc.maxHeight,
				frameRate(c.acc.maxFramerateDuration))

		case media.MediaTypeAudio:
			ref := tracks[set.tracks[0]]
			if ref.Info.Tags.LangStr != "" || ref.Info.Tags.Label != "" {
				// port of VOD_DASH_MANIFEST_ADAPTATION_HEADER_AUDIO_LANG
				// (A2b/D12: an empty resolved lang prints as "und", see
				// dashLang; the header condition above is untouched so the
				// no-lang case still takes the header below)
				fmt.Fprintf(b, "    <AdaptationSet\n"+
					"        id=\"%d\"\n"+
					"        lang=\"%s\"\n"+
					"        label=\"%s\"\n"+
					"        segmentAlignment=\"true\">\n",
					set.id, dashLang(ref.Info.Tags.LangStr), ref.Info.Tags.Label)
			} else {
				// port of VOD_DASH_MANIFEST_ADAPTATION_HEADER_AUDIO
				fmt.Fprintf(b, "    <AdaptationSet\n"+
					"        id=\"%d\"\n"+
					"        segmentAlignment=\"true\">\n", set.id)
			}
			if ref.Info.CodecID == media.CodecEAC3 {
				// port of VOD_DASH_MANIFEST_AUDIO_CHANNEL_CONFIG_EAC3
				var layout uint64
				if ref.Info.Audio != nil {
					layout = ref.Info.Audio.ChannelLayout
				}
				fmt.Fprintf(b, "      <AudioChannelConfiguration\n"+
					"          schemeIdUri=\"tag:dolby.com,2014:dash:audio_channel_configuration:2011\"\n"+
					"          value=\"%s\"/>\n",
					strconv.FormatUint(uint64(eac3ChannelConfig(layout)), 16))
			} else {
				// port of VOD_DASH_MANIFEST_AUDIO_CHANNEL_CONFIG
				// (dash_packager.c:92-96): value is hardcoded to 1, with
				// a TODO asking whether it should be the channel count
				b.WriteString("      <AudioChannelConfiguration\n" +
					"          schemeIdUri=\"urn:mpeg:dash:23003:3:audio_channel_configuration:2011\"\n" +
					"          value=\"1\"/>\n")
			}

		case media.MediaTypeSubtitle:
			if c.cfg.SubtitleFormat == SubtitleSMPTETT {
				ref := tracks[set.tracks[0]]
				// port of VOD_DASH_MANIFEST_ADAPTATION_HEADER_SUBTITLE_SMPTE_TT
				// (A2b/D12: same empty-lang default as audio, see dashLang)
				fmt.Fprintf(b, "    <AdaptationSet\n"+
					"        contentType=\"text\"\n"+
					"        lang=\"%s\"\n"+
					"        label=\"%s\">\n",
					dashLang(ref.Info.Tags.LangStr), ref.Info.Tags.Label)
				break
			}
			// WebVTT: one adaptation set with a single whole-file
			// representation (dash_packager.c:897-932). An embedded Matroska
			// track is addressed by its -t<N> token (sub-t2.vtt, task B1b); a
			// side-file .vtt asset keeps the reference's un-tokened shape,
			// including no Role element (pinned by snapshots).
			cur := tracks[set.tracks[0]]
			repID := cur.SubtitleToken
			if repID == "" {
				repID = strings.TrimSuffix(trackSpec(in.HasMultiSequences, cur.SequenceIndex, cur.Index, cur.Info.MediaType), "-")
			}
			curBase := c.base
			if c.cfg.Format == FormatSegmentList {
				curBase, _ = segmentListBase(c.base, c.setURI, cur)
			}
			role := ""
			if cur.SubtitleToken != "" {
				role = "      <Role schemeIdUri=\"urn:mpeg:dash:role:2011\" value=\"subtitle\"/>\n"
			}
			// port of VOD_DASH_MANIFEST_ADAPTATION_SUBTITLE_VTT
			// (dash_packager.c:133-144; A2b/D12: same empty-lang default as
			// audio, see dashLang — the textstream_<lang> id below keeps the
			// raw RFC 5646 code, exactly like the C's lang_code argument)
			fmt.Fprintf(b, "    <AdaptationSet\n"+
				"        contentType=\"text\"\n"+
				"        lang=\"%s\"\n"+
				"        label=\"%s\"\n"+
				"        mimeType=\"text/vtt\">\n"+
				"%s"+
				"      <Representation\n"+
				"          id=\"textstream_%s_%d\"\n"+
				"          bandwidth=\"0\">\n"+
				"        <BaseURL>%s%s-%s%s.vtt</BaseURL>\n"+
				"      </Representation>\n"+
				"    </AdaptationSet>\n",
				dashLang(cur.Info.Tags.LangStr), cur.Info.Tags.Label,
				role,
				cur.RFC5646Lang, c.subID,
				curBase, c.cfg.SubtitlePrefix, spec, repID)
			c.subID++
			continue
		}

		// reference track: video uses the LAST track, audio/subtitle the
		// FIRST (an explicit compatibility hack, dash_packager.c:843/860/890)
		var ref Track
		if mt == media.MediaTypeVideo {
			ref = tracks[set.tracks[len(set.tracks)-1]]
		} else {
			ref = tracks[set.tracks[0]]
		}
		refCodec := codecInfoFor(ref.Info.CodecID)

		// get the segment index start number
		// (dash_packager.c:943-944)
		if len(c.durs[mt].Items) == 0 {
			return fmt.Errorf("dash: no segment durations for media type %d", mt)
		}
		startNumber := c.durs[mt].Items[c.cursors[si]].SegmentIndex

		// print the segment template
		clipRelative := uint32(0)
		if clip == 0 {
			clipRelative = in.InitialSegmentClipRelativeIndex
		}
		var segmentCount uint32
		switch c.cfg.Format {
		case FormatSegmentTemplate:
			// increment the cursor past this clip's items (the count
			// itself is unused, dash_packager.c:949-953)
			clipSegmentCount(c.durs[mt], &c.cursors[si])
			writeSegmentTemplate(b, c, startNumber, clipRelative, spec, refCodec)
		case FormatSegmentTimeline:
			writeSegmentTimeline(b, c, startNumber, clipStartTime, spec, refCodec, mt, si)
		case FormatSegmentList:
			if in.UseDiscontinuity {
				segmentCount = clipSegmentCount(c.durs[mt], &c.cursors[si])
			} else {
				segmentCount = c.durs[mt].SegmentCount
			}
		}

		// print the representations
		for _, ti := range set.tracks {
			cur := tracks[ti]
			repID := trackSpec(in.HasMultiSequences, cur.SequenceIndex, cur.Index, cur.Info.MediaType)
			ci := codecInfoFor(cur.Info.CodecID)
			switch mt {
			case media.MediaTypeVideo:
				// port of VOD_DASH_MANIFEST_REPRESENTATION_HEADER_VIDEO
				// (dash_packager.c:67-77)
				var w, h uint16
				if cur.Info.Video != nil {
					w, h = cur.Info.Video.Width, cur.Info.Video.Height
				}
				fmt.Fprintf(b, "      <Representation\n"+
					"          id=\"%s\"\n"+
					"          mimeType=\"%s\"\n"+
					"          codecs=\"%s\"\n"+
					"          width=\"%d\"\n"+
					"          height=\"%d\"\n"+
					"          frameRate=\"%s\"\n"+
					"          sar=\"1:1\"\n"+
					"          startWithSAP=\"1\"\n"+
					"          bandwidth=\"%d\">\n",
					repID, ci.mimeType, dashCodecName(&cur.Info),
					w, h,
					frameRate(cur.Info.MinFrameDuration),
					cur.Info.Bitrate)
			case media.MediaTypeAudio:
				// port of VOD_DASH_MANIFEST_REPRESENTATION_HEADER_AUDIO
				// (dash_packager.c:104-111)
				var sampleRate uint32
				if cur.Info.Audio != nil {
					sampleRate = cur.Info.Audio.SampleRate
				}
				fmt.Fprintf(b, "      <Representation\n"+
					"          id=\"%s\"\n"+
					"          mimeType=\"%s\"\n"+
					"          codecs=\"%s\"\n"+
					"          audioSamplingRate=\"%d\"\n"+
					"          startWithSAP=\"1\"\n"+
					"          bandwidth=\"%d\">\n",
					repID, ci.mimeType, dashCodecName(&cur.Info),
					sampleRate, cur.Info.Bitrate)
			case media.MediaTypeSubtitle:
				repID = strings.TrimSuffix(repID, "-")
				// port of VOD_DASH_MANIFEST_REPRESENTATION_HEADER_SUBTITLE_SMPTE_TT
				fmt.Fprintf(b, "      <Representation\n"+
					"          id=\"%s\"\n"+
					"          mimeType=\"application/mp4\"\n"+
					"          codecs=\"stpp\"\n"+
					"          startWithSAP=\"1\"\n"+
					"          bandwidth=\"0\">\n", repID)
			}

			if c.cfg.Format == FormatSegmentList {
				seqIdx := cur.SequenceIndex
				curBase, seqIdx := segmentListBaseFor(c.base, c.setURI, cur, seqIdx)
				writeSegmentList(b, c, startNumber, spec, cur, seqIdx, curBase, segmentCount)
			}

			// port of VOD_DASH_MANIFEST_REPRESENTATION_FOOTER
			b.WriteString("      </Representation>\n")
		}

		// port of VOD_DASH_MANIFEST_ADAPTATION_FOOTER
		b.WriteString("    </AdaptationSet>\n")
	}

	// port of VOD_DASH_MANIFEST_PERIOD_FOOTER
	b.WriteString("  </Period>\n")
	return nil
}

// clipSegmentCount ports dash_packager_get_cur_clip_segment_count
// (vod/dash/dash_packager.c:385-411): sums repeat counts up to (not
// including) the next discontinuity and advances the cursor.
func clipSegmentCount(durs *segment.SegmentDurations, cursor *int) uint32 {
	var result uint32
	first := true
	for *cursor < len(durs.Items) {
		it := &durs.Items[*cursor]
		if it.Discontinuity && !first {
			break
		}
		first = false
		result += it.RepeatCount
		*cursor++
	}
	return result
}

// writeSegmentTemplate ports dash_packager_write_segment_template
// (vod/dash/dash_packager.c:413-456): the fixed-duration SegmentTemplate.
// The `i<N>-` index shift is emitted only in discontinuity mode when
// start_number exceeds the clip-relative index (dash_packager.c:427-433);
// otherwise, outside discontinuity mode, numbering restarts at 1. Note the
// media template carries the shift but no clip spec, while initialization
// carries the clip spec but no shift.
func writeSegmentTemplate(b *strings.Builder, c *periodCtx, startNumber, clipRelative uint32, spec string, ci codecInfo) {
	shift := ""
	if c.in.UseDiscontinuity {
		if startNumber > clipRelative {
			shift = "i" + strconv.FormatUint(uint64(startNumber-clipRelative), 10) + "-"
			startNumber = clipRelative
		}
	} else {
		startNumber = 0
	}
	// port of VOD_DASH_MANIFEST_SEGMENT_TEMPLATE_FIXED
	// (dash_packager.c:148-155). SegmentTemplate is printed at
	// AdaptationSet level from the reference track, so MP4 and WebM
	// representations cannot mix in one set.
	fmt.Fprintf(b, "        <SegmentTemplate\n"+
		"            timescale=\"1000\"\n"+
		"            media=\"%s%s-$Number$-%s$RepresentationID$.%s\"\n"+
		"            initialization=\"%s%s-%s$RepresentationID$.%s\"\n"+
		"            duration=\"%d\"\n"+
		"            startNumber=\"%d\">\n"+
		"        </SegmentTemplate>\n",
		c.base, c.cfg.FragmentPrefix, shift, ci.fragExt,
		c.base, c.cfg.InitPrefix, spec, ci.initExt,
		c.segConf.SegmentDuration,
		startNumber+1)
}

// writeSegmentTimeline ports dash_packager_write_segment_timeline
// (vod/dash/dash_packager.c:458-541): the SegmentTemplate + SegmentTimeline.
// `timescale="1000"` is hardcoded; `d` values are rescaled from the track
// timescale to ms. There is no presentationTimeOffset: the equivalent lives
// in the first `<S t>` (dash_packager.c:476-483). `r` counts ADDITIONAL
// repeats (r=2 means three segments); items with repeat_count 0 emit nothing.
func writeSegmentTimeline(b *strings.Builder, c *periodCtx, startNumber uint32, clipStartTime uint64, spec string, ci codecInfo, mt media.MediaType, si int) {
	durs := c.durs[mt]
	var startTime uint64
	if durs.StartTime > clipStartTime {
		startTime = durs.StartTime - clipStartTime
	}
	// port of VOD_DASH_MANIFEST_SEGMENT_TEMPLATE_HEADER
	// (dash_packager.c:157-163)
	fmt.Fprintf(b, "        <SegmentTemplate\n"+
		"            timescale=\"1000\"\n"+
		"            media=\"%s%s-$Number$-$RepresentationID$.%s\"\n"+
		"            initialization=\"%s%s-%s$RepresentationID$.%s\"\n"+
		"            startNumber=\"%d\">\n"+
		"            <SegmentTimeline>\n",
		c.base, c.cfg.FragmentPrefix, ci.fragExt,
		c.base, c.cfg.InitPrefix, spec, ci.initExt,
		startNumber+1)

	first := true
	for c.cursors[si] < len(durs.Items) {
		it := &durs.Items[c.cursors[si]]
		// stop on discontinuity, will get called again for the next
		// period
		if it.Discontinuity && !first {
			break
		}
		duration := uint32(media.RescaleTime(it.Duration, durs.Timescale, 1000))
		if first && startTime != 0 {
			// output the time
			if it.RepeatCount == 1 {
				// port of VOD_DASH_MANIFEST_SEGMENT_TIME
				fmt.Fprintf(b, "                <S t=\"%d\" d=\"%d\"/>\n", startTime, duration)
			} else if it.RepeatCount > 1 {
				// port of VOD_DASH_MANIFEST_SEGMENT_REPEAT_TIME
				fmt.Fprintf(b, "                <S t=\"%d\" d=\"%d\" r=\"%d\"/>\n",
					startTime, duration, it.RepeatCount-1)
			}
		} else {
			// don't output the time
			if it.RepeatCount == 1 {
				// port of VOD_DASH_MANIFEST_SEGMENT
				fmt.Fprintf(b, "                <S d=\"%d\"/>\n", duration)
			} else if it.RepeatCount > 1 {
				// port of VOD_DASH_MANIFEST_SEGMENT_REPEAT
				fmt.Fprintf(b, "                <S d=\"%d\" r=\"%d\"/>\n", duration, it.RepeatCount-1)
			}
		}
		first = false
		c.cursors[si]++
	}

	// port of VOD_DASH_MANIFEST_SEGMENT_TEMPLATE_FOOTER
	b.WriteString("            </SegmentTimeline>\n" +
		"        </SegmentTemplate>\n")
}

// segmentListBase ports dash_packager_get_segment_list_base_url
// (vod/dash/dash_packager.c:543-573): with an empty base URL there is no
// base; otherwise base + (track file URI, dropping the sequence index since
// the URI addresses the file directly, else the set URI) + '/'.
func segmentListBase(base, setURI string, cur Track) (string, uint32) {
	return segmentListBaseFor(base, setURI, cur, cur.SequenceIndex)
}

func segmentListBaseFor(base, setURI string, cur Track, seqIdx uint32) (string, uint32) {
	if base == "" {
		return "", seqIdx
	}
	if cur.FileURI != "" {
		// no need to pass the sequence index since we have a direct uri
		return base + cur.FileURI + "/", InvalidSequenceIndex
	}
	return base + setURI + "/", seqIdx
}

// writeSegmentList ports dash_packager_write_segment_list
// (vod/dash/dash_packager.c:575-632): a per-representation SegmentList with
// an explicit init URL and one SegmentURL per segment, numbered from
// start_number+1.
func writeSegmentList(b *strings.Builder, c *periodCtx, startNumber uint32, spec string, cur Track, seqIdx uint32, curBase string, segmentCount uint32) {
	repID := trackSpec(c.in.HasMultiSequences, seqIdx, cur.Index, cur.Info.MediaType)
	ci := codecInfoFor(cur.Info.CodecID)
	// the startNumber header is relative to the clip only for the first
	// period (dash_packager.c:610)
	headerStart := uint32(1)
	if c.clip == 0 {
		headerStart = c.in.InitialSegmentClipRelativeIndex + 1
	}
	// port of VOD_DASH_MANIFEST_SEGMENT_LIST_HEADER
	// (dash_packager.c:182-184)
	fmt.Fprintf(b, "        <SegmentList timescale=\"1000\" duration=\"%d\" startNumber=\"%d\">\n"+
		"          <Initialization sourceURL=\"%s%s-%s%s.%s\"/>\n",
		c.segConf.SegmentDuration, headerStart,
		curBase, c.cfg.InitPrefix, spec, repID, ci.initExt)
	for i := uint32(0); i < segmentCount; i++ {
		// port of VOD_DASH_MANIFEST_SEGMENT_URL (dash_packager.c:186-187)
		fmt.Fprintf(b, "          <SegmentURL media=\"%s%s-%d-%s.%s\"/>\n",
			curBase, c.cfg.FragmentPrefix, startNumber+i+1, repID, ci.fragExt)
	}
	// port of VOD_DASH_MANIFEST_SEGMENT_LIST_FOOTER
	b.WriteString("        </SegmentList>\n")
}

// writeLiveHeader ports VOD_DASH_MANIFEST_HEADER_LIVE
// (vod/dash/dash_packager.c:23-39).
func writeLiveHeader(b *strings.Builder, cfg Config, segConf *segment.Conf, durs *segment.SegmentDurations, in Input, now time.Time) {
	minUpdatePeriod := segConf.SegmentDuration / 2
	var segmentBaseTime uint64
	if in.Timing.SegmentBaseTime != media.SegmentBaseTimeRelative {
		segmentBaseTime = in.Timing.SegmentBaseTime
	}
	var window, endTime uint64
	if durs != nil {
		window = durs.Duration
		endTime = durs.EndTime
	}
	delay := presentationDelay(now, durs)
	formatTS := func(ms uint64) string {
		return time.Unix(int64(ms/1000), 0).UTC().Format("2006-01-02T15:04:05Z")
	}
	fmt.Fprintf(b, "<?xml version=\"1.0\"?>\n"+
		"<MPD\n"+
		"    xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"\n"+
		"    xmlns=\"urn:mpeg:dash:schema:mpd:2011\"\n"+
		"    xsi:schemaLocation=\"urn:mpeg:dash:schema:mpd:2011 http://standards.iso.org/ittf/PubliclyAvailableStandards/MPEG-DASH_schema_files/DASH-MPD.xsd\"\n"+
		"    type=\"dynamic\"\n"+
		"    minimumUpdatePeriod=\"PT%d.%03dS\"\n"+
		"    availabilityStartTime=\"%s\"\n"+
		"    publishTime=\"%s\"\n"+
		"    timeShiftBufferDepth=\"PT%d.%03dS\"\n"+
		"    minBufferTime=\"PT%d.%03dS\"\n"+
		"    suggestedPresentationDelay=\"PT%d.%03dS\"\n"+
		"    profiles=\"%s\">\n"+
		"  <UTCTiming\n"+
		"    schemeIdUri=\"urn:mpeg:dash:utc:direct:2014\"\n"+
		"    value=\"%s\"/>\n",
		minUpdatePeriod/1000, minUpdatePeriod%1000,
		formatTS(segmentBaseTime),
		formatTS(endTime),
		window/1000, window%1000,
		segConf.MaxSegmentDuration/1000, segConf.MaxSegmentDuration%1000,
		delay/1000, delay%1000,
		cfg.Profiles,
		now.Format("2006-01-02T15:04:05Z"))
}

// presentationDelay ports dash_packager_get_presentation_delay
// (vod/dash/dash_packager.c:1258-1278): now minus the start of the
// third-from-last segment, floored at 0.
func presentationDelay(now time.Time, durs *segment.SegmentDurations) uint64 {
	if durs == nil || len(durs.Items) == 0 {
		return 0
	}
	ref := segmentTime(durs, 3)
	current := uint64(now.Unix() * 1000)
	if current > ref {
		return current - ref
	}
	return 0
}

// segmentTime ports dash_packager_get_segment_time
// (vod/dash/dash_packager.c:1232-1256).
func segmentTime(durs *segment.SegmentDurations, skip uint32) uint64 {
	cur := len(durs.Items) - 1
	for {
		it := &durs.Items[cur]
		if it.RepeatCount >= skip {
			return it.Time + uint64(it.RepeatCount-skip)*it.Duration
		}
		if it.Discontinuity || cur == 0 {
			break
		}
		skip -= it.RepeatCount
		cur--
	}
	return durs.Items[cur].Time
}

// ExpandSegmentTemplate substitutes $Number$ and $RepresentationID$ in a
// SegmentTemplate media/initialization URL, reproducing exactly the segment
// and init URIs the manifest advertises.
func ExpandSegmentTemplate(tmpl string, number uint32, repID string) string {
	s := strings.ReplaceAll(tmpl, "$Number$", strconv.FormatUint(uint64(number), 10))
	return strings.ReplaceAll(s, "$RepresentationID$", repID)
}
