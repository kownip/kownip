package vod

// Probe / MediaInfo mapper (stage 4, docs/api.md §3; plan in
// docs/plans/audit-mediainfo-fields.md §5).
//
// The mapper is deliberately thin: it only translates an uncached
// httpx.Asset (the parse result ProbeAsset produces) into the public DTO.
// Semantics that differ from the serving path are applied here, not in the
// readers:
//
//   - Language is the raw ISO 639-2 tag (Tags.LangStr), never the RFC 5646
//     form ServeTracks resolves for manifests.
//   - Tracks are not filtered and not rescaled to 90 kHz.
//   - Default is the container's flag for Matroska and the first-track-of-each-
//     type convention for ISO BMFF, whose tkhd has no default flag.
//   - HDR is computed for Probe only: ISO BMFF from the AVC/HEVC SPS,
//     Matroska from Colour/TransferCharacteristics. The manifest field
//     (VideoInfo.TransferChr) is untouched so HLS VIDEO-RANGE output does not
//     move for files that newly parse these values.
//
// Subtitles: Probe reports the container's own codec/format for every text
// track (Matroska SRT/ASS/SSA/WebVTT, ISO BMFF mov_text) and Title from the
// container (Matroska TrackName, ISO BMFF trak/udta/name or a non-generic
// hdlr name).
//
// Known deviations, returned empty and listed in the stage report:
// edit-list-adjusted durations, MKV per-track durations, and the
// missing-Duration MKV fallback (such a file fails to parse, as it does on the
// serving path).

import (
	"strconv"

	"github.com/kownip/vod/internal/codec"
	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/media"
)

// mediaInfoFromAsset maps one uncached Probe asset to the public DTO.
// version is the File.Version() the asset was parsed from.
func mediaInfoFromAsset(asset *httpx.Asset, version string) *MediaInfo {
	info := &MediaInfo{
		ID:         asset.ID,
		Container:  containerName(asset),
		Version:    version,
		SizeBytes:  asset.FileSize,
		DurationMS: asset.DurationMillis,
		BitrateBPS: probeBitrate(asset.FileSize, asset.DurationMillis),
		Tracks:     make([]Track, 0, len(asset.Tracks)),
	}
	for i := range asset.Tracks {
		info.Tracks = append(info.Tracks, probeTrack(i, asset.Format, &asset.Tracks[i]))
	}
	return info
}

// containerName maps the demuxer + DocType to the DTO's container string.
func containerName(asset *httpx.Asset) string {
	switch asset.Format {
	case media.FormatIDMP4:
		return "mp4"
	case media.FormatIDMKV:
		if asset.DocType == "webm" {
			return "webm"
		}
		return "matroska"
	case media.FormatIDWebVTT:
		return "webvtt"
	}
	return ""
}

// probeBitrate is the whole-file bitrate from size and duration (audit §3);
// 0 when the duration is unknown.
func probeBitrate(size int64, durationMS uint64) uint64 {
	if size <= 0 || durationMS == 0 {
		return 0
	}
	return uint64(size) * 8 * 1000 / durationMS
}

func probeTrack(index int, format media.FormatID, t *media.Track) Track {
	out := Track{
		// Index is the position in MediaInfo.Tracks, stable for one Version.
		Index:      index,
		Number:     int(t.Index) + 1,
		Type:       probeTrackType(t.MediaInfo.MediaType),
		Codec:      codec.CodecName(&t.MediaInfo, nil),
		CodecName:  codec.TrackName(t.MediaInfo.CodecID),
		Language:   t.MediaInfo.Tags.LangStr,
		Title:      probeTitle(format, t),
		Default:    probeDefault(format, t),
		Forced:     t.Forced,
		DurationMS: uint64(t.MediaInfo.DurationMillis),
		BitrateBPS: uint64(t.MediaInfo.Bitrate),
	}
	if t.MediaInfo.MediaType == media.MediaTypeSubtitle {
		out.SubtitleFormat = probeSubtitleFormat(t.MediaInfo.CodecID)
		if format == media.FormatIDMP4 && t.MediaInfo.CodecID == media.CodecWebVTT {
			// WebVTT stored in ISO BMFF samples (wvtt boxes) is not packaged
			// by vod yet: a distinct format string keeps CanServe honest
			// (webvtt is servable only from MKV and sidecar .vtt files).
			out.SubtitleFormat = "wvtt"
		}
		// The raw .sup route (B4b) is MKV-only and PGS-only. CanServe/Reason
		// stay unchanged: the track is still subtitle_image_based for the
		// manifest and WebVTT paths, and RawSubtitle is how a caller learns
		// that the bitmap track can be fetched as a file.
		if format == media.FormatIDMKV && t.MediaInfo.CodecID == media.CodecPGS {
			out.RawSubtitle = "sub-t" + strconv.Itoa(out.Number) + ".sup"
		}
	}
	if v := t.MediaInfo.Video; v != nil {
		out.Video = &VideoInfo{
			Width:     int(v.Width),
			Height:    int(v.Height),
			FrameRate: probeFrameRate(format, t),
			HDR:       probeHDR(format, t),
		}
	}
	if a := t.MediaInfo.Audio; a != nil {
		out.Audio = &AudioInfo{
			Channels:   int(a.Channels),
			SampleRate: int(a.SampleRate),
			Layout:     probeLayout(a),
		}
	}
	return out
}

// probeSubtitleFormat maps a subtitle codec to the DTO's format string
// (docs/api.md §3). Image-based formats are listed so CanServe can refuse
// them as subtitle_image_based; no OCR and no burn-in exists.
func probeSubtitleFormat(codecID media.CodecID) string {
	switch codecID {
	case media.CodecWebVTT:
		return "webvtt"
	case media.CodecSRT:
		return "srt"
	case media.CodecASS:
		return "ass"
	case media.CodecSSA:
		return "ssa"
	case media.CodecMovText:
		return "mov_text"
	case media.CodecPGS:
		return "pgs"
	case media.CodecVobSub:
		return "vobsub"
	case media.CodecDVBSub:
		return "dvb"
	case media.CodecTTML:
		return "ttml"
	case media.CodecCEA608:
		return "cea608"
	}
	return ""
}

// probeTrackType maps a media.MediaType to the DTO's TrackType.
func probeTrackType(mt media.MediaType) TrackType {
	switch mt {
	case media.MediaTypeVideo:
		return TrackVideo
	case media.MediaTypeAudio:
		return TrackAudio
	case media.MediaTypeSubtitle:
		return TrackSubtitle
	}
	return ""
}

// probeTitle reports the container's own track title: Matroska's TrackName, or
// an ISO BMFF text track's trak/udta/name (task B1c). MP4 A/V tracks carry no
// title in this build (the stage-4 deviation): the reader fills Tags.Title for
// subtitle tracks only.
func probeTitle(format media.FormatID, t *media.Track) string {
	switch format {
	case media.FormatIDMKV, media.FormatIDMP4:
		return t.MediaInfo.Tags.Title
	}
	return ""
}

// probeDefault: Matroska parses TrackFlagDefault (0x88, default 1); ISO BMFF
// has no per-track default flag, so the first track of each type is the
// documented convention.
func probeDefault(format media.FormatID, t *media.Track) bool {
	switch format {
	case media.FormatIDMP4:
		return t.Index == 0
	case media.FormatIDMKV:
		return t.MediaInfo.Tags.IsDefault
	}
	return false
}

// probeFrameRate is timescale/min_frame_duration, or 0 when the frame table
// proves the rate is variable. The reader does not average VFR streams;
// api.md §3 asks for 0 in that case.
//
// Matroska gets one tick of tolerance: its timescale is 1 ms, so a 33 1/3 ms
// frame is stored as alternating 33/34-tick durations. Treating that
// quantisation as VFR would report 0 for every MKV (audit §4.2 #3 expects
// 1000/33 = 30.303). MP4 keeps strict equality.
func probeFrameRate(format media.FormatID, t *media.Track) float64 {
	if t.MediaInfo.MinFrameDuration == 0 || t.MediaInfo.Timescale == 0 || len(t.Frames) == 0 {
		return 0
	}
	var tol uint32
	if format == media.FormatIDMKV {
		tol = 1
	}
	lo, hi := t.Frames[0].Duration, t.Frames[0].Duration
	for i := 1; i < len(t.Frames); i++ {
		d := t.Frames[i].Duration
		if d < lo {
			lo = d
		}
		if d > hi {
			hi = d
		}
	}
	if hi-lo > tol {
		return 0
	}
	return float64(t.MediaInfo.Timescale) / float64(t.MediaInfo.MinFrameDuration)
}

// probeHDR maps the transfer characteristics. Dolby Vision wins (its samples
// are PQ too); otherwise 16 is PQ (hdr10), 18 is HLG, and everything else is
// SDR (""). ISO BMFF values come from the AVC/HEVC SPS; Matroska values come
// from Colour/TransferCharacteristics.
func probeHDR(format media.FormatID, t *media.Track) string {
	v := t.MediaInfo.Video
	if v == nil || t.MediaInfo.MediaType != media.MediaTypeVideo {
		return ""
	}
	if v.DoviProfile != 0 || v.DoviLevel != 0 {
		return "dolby_vision"
	}
	var chr uint8
	switch format {
	case media.FormatIDMP4:
		switch t.MediaInfo.CodecID {
		case media.CodecAVC, media.CodecHEVC:
			if c, err := codec.TransferCharacteristics(t.MediaInfo.CodecID, t.MediaInfo.ExtraData); err == nil {
				chr = c
			}
		}
	case media.FormatIDMKV:
		chr = v.ColourTransfer
	}
	switch chr {
	case 16:
		return "hdr10"
	case 18:
		return "hlg"
	}
	return ""
}

// probeLayout prefers the parsed channel layout and falls back to the common
// channel counts (1/2/6) when the container only declares a count.
func probeLayout(a *media.AudioInfo) string {
	if name := codec.ChannelLayoutName(a.ChannelLayout); name != "" {
		return name
	}
	switch a.Channels {
	case 1:
		return "mono"
	case 2:
		return "stereo"
	case 6:
		return "5.1"
	}
	return ""
}
