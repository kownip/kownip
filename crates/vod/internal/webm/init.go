package webm

import (
	"fmt"

	"github.com/kownip/vod/internal/media"
)

// Matroska CodecID strings for the DASH-WebM codec set, porting the traject
// side of mkv_codec_types[] (vod/mkv/mkv_defs.c:6-25): mkv_write_track
// (mkv_builder.c:368-376) looks the string up by codec_id and writes it as
// TrackCodecID. Only the codecs the DASH WebM descriptors accept
// (ngx_http_vod_dash.c:18-20: VP8/VP9/AV1/Vorbis/Opus) are mapped; anything
// else is an error, since the router mask guarantees it never arrives here.
func codecIDString(c media.CodecID) (string, error) { // port of mkv_codec_types (vod/mkv/mkv_defs.c:6-25)
	switch c {
	case media.CodecVP8:
		return "V_VP8", nil
	case media.CodecVP9:
		return "V_VP9", nil
	case media.CodecAV1:
		return "V_AV1", nil
	case media.CodecVorbis:
		return "A_VORBIS", nil
	case media.CodecOpus:
		return "A_OPUS", nil
	}
	return "", fmt.Errorf("webm: codec %d has no Matroska CodecID", uint32(c))
}

// opusHeadMagic heads a valid Opus CodecPrivate (RFC 7845 §5.1).
const opusHeadMagic = "OpusHead"

// opusPrivate returns the CodecPrivate bytes for an Opus TrackEntry
// (deviation D-W4, see webm.go): the served extra data verbatim when it is
// already a valid OpusHead (the MP4-reader case: dOps converted to OpusHead
// by the demuxer, 19 bytes), else a spec-correct OpusHead rebuilt from the
// track's honest fields — channels and input sample rate from the audio
// info, pre-skip from CodecDelay (nanoseconds at 48 kHz), output gain 0,
// channel mapping family 0.
//
// The rebuild path exists because the MKV reader carries the C's 11-byte
// dOps synth blob as Opus extra data (mkv_format.c:986-989, unconditional),
// and writing that blob as CodecPrivate makes ffmpeg reject the init
// ("Invalid extradata size: 11", rc=183, measured 2026-10-20). For the
// corpus file the rebuilt bytes equal the source file's CodecPrivate
// exactly (magic + 01 + 01 ch + 312 pre-skip + 48000 Hz + gain 0 + map 0).
func opusPrivate(info *media.MediaInfo) []byte {
	if len(info.ExtraData) >= 19 && string(info.ExtraData[:8]) == opusHeadMagic {
		return info.ExtraData
	}
	var channels uint16
	var sampleRate uint32
	if info.Audio != nil {
		channels = info.Audio.Channels
		sampleRate = info.Audio.SampleRate
	}
	// port of the codec_delay contract (mp4_parser.c:55-60, mkv reader):
	// CodecDelay is nanoseconds of pre-skip at 48 kHz.
	preSkip := uint16(info.CodecDelay * 48000 / 1000000000)
	head := make([]byte, 0, 19)
	head = append(head, opusHeadMagic...)
	head = append(head, 0x01, byte(channels),
		byte(preSkip), byte(preSkip>>8),
		byte(sampleRate), byte(sampleRate>>8), byte(sampleRate>>16), byte(sampleRate>>24),
		0x00, 0x00, 0x00)
	return head
}

// InitParams are the inputs to BuildInitSegment: one request track, already
// filtered and rescaled to the request timescale (90000), with its full-file
// duration in MediaInfo.DurationMillis.
type InitParams struct {
	Track media.Track
	// TrackUID is md5(request_uri)[:8] (TrackUIDFromURI).
	TrackUID uint64
}

// writeInfo ports mkv_write_info (vod/mkv/mkv_builder.c:215-238): Info with
// TimecodeScale 1,000,000 ns, Duration as float64 milliseconds, and the two
// app strings.
func writeInfo(buf []byte, durationMillis uint64) []byte { // port of mkv_write_info (vod/mkv/mkv_builder.c:215)
	return master8(buf, idInfo, func(buf []byte) []byte {
		buf = uintElement(buf, idTimecodeScale, timecodeScaleNS)
		buf = appendID(buf, idDuration)
		buf = appendFloat(buf, float64(durationMillis))
		buf = appendID(buf, idMuxingApp)
		buf = appendString(buf, []byte(writingApp))
		buf = appendID(buf, idWritingApp)
		buf = appendString(buf, []byte(writingApp))
		return buf
	})
}

// writeTrackVideo ports mkv_write_track_video (vod/mkv/mkv_builder.c:299):
// Video with pixel width/height.
func writeTrackVideo(buf []byte, track *media.Track) []byte { // port of mkv_write_track_video (vod/mkv/mkv_builder.c:299)
	return master8(buf, idTrackVideo, func(buf []byte) []byte {
		var w, h uint64
		if track.MediaInfo.Video != nil {
			w, h = uint64(track.MediaInfo.Video.Width), uint64(track.MediaInfo.Video.Height)
		}
		buf = uintElement(buf, idPixelWidth, w)
		buf = uintElement(buf, idPixelHeight, h)
		return buf
	})
}

// writeTrackAudio ports mkv_write_track_audio (vod/mkv/mkv_builder.c:323):
// Audio with sampling frequency (float), channels, and bit depth only when
// nonzero.
func writeTrackAudio(buf []byte, track *media.Track) []byte { // port of mkv_write_track_audio (vod/mkv/mkv_builder.c:323)
	return master8(buf, idTrackAudio, func(buf []byte) []byte {
		var rate float64
		var channels uint64
		var bitDepth uint64
		if track.MediaInfo.Audio != nil {
			rate = float64(track.MediaInfo.Audio.SampleRate)
			channels = uint64(track.MediaInfo.Audio.Channels)
			bitDepth = uint64(track.MediaInfo.Audio.BitsPerSample)
		}
		buf = appendID(buf, idSamplingFreq)
		buf = appendFloat(buf, rate)
		buf = uintElement(buf, idChannels, channels)
		if bitDepth != 0 {
			buf = uintElement(buf, idBitDepth, bitDepth)
		}
		return buf
	})
}

// writeTrack ports mkv_write_track (vod/mkv/mkv_builder.c:353-411): one
// TrackEntry with fixed TrackNumber 1 ("can use fixed '1' since the tracks
// are not muxed together"), TrackUID, CodecID, CodecDelay when nonzero,
// CodecPrivate (audio Opus only, D-W4; video omitted, D-W3), TrackType and
// the Video/Audio sub-element. DRM ContentEncodings are not ported (no DRM
// in this server, PLAN.md non-goal).
func writeTrack(buf []byte, track *media.Track, trackUID uint64) ([]byte, error) { // port of mkv_write_track (vod/mkv/mkv_builder.c:353)
	codecStr, err := codecIDString(track.MediaInfo.CodecID)
	if err != nil {
		return nil, err
	}
	var trackType uint64
	switch track.MediaInfo.MediaType {
	case media.MediaTypeVideo:
		trackType = trackTypeVideo
	case media.MediaTypeAudio:
		trackType = trackTypeAudio
	default:
		return nil, fmt.Errorf("webm: media type %d is not servable over WebM", uint32(track.MediaInfo.MediaType))
	}
	var audioPrivate []byte
	if track.MediaInfo.CodecID == media.CodecOpus {
		audioPrivate = opusPrivate(&track.MediaInfo)
	} else if track.MediaInfo.MediaType == media.MediaTypeAudio && len(track.MediaInfo.ExtraData) > 0 {
		// Vorbis (or any future WebM audio): the file's blob verbatim.
		// No corpus fixture exercises this; see the coverage test.
		audioPrivate = track.MediaInfo.ExtraData
	}
	buf = master8(buf, idTrackEntry, func(buf []byte) []byte {
		buf = uintElement(buf, idTrackNumber, 1)
		buf = uintElement(buf, idTrackUID, trackUID)
		buf = appendID(buf, idTrackCodecID)
		buf = appendString(buf, []byte(codecStr))
		if track.MediaInfo.CodecDelay != 0 {
			buf = uintElement(buf, idCodecDelay, track.MediaInfo.CodecDelay)
		}
		if len(audioPrivate) > 0 {
			buf = appendID(buf, idCodecPrivate)
			buf = appendString(buf, audioPrivate)
		}
		buf = uintElement(buf, idTrackType, trackType)
		switch track.MediaInfo.MediaType {
		case media.MediaTypeVideo:
			buf = writeTrackVideo(buf, track)
		case media.MediaTypeAudio:
			buf = writeTrackAudio(buf, track)
		}
		return buf
	})
	return buf, nil
}

// BuildInitSegment ports mkv_write_init_segment + mkv_build_init_segment
// (vod/mkv/mkv_builder.c:456-518): the static EBML header, then a Segment
// carrying Info and a single-track Tracks.
//
// One deviation (D-W1): the Segment uses the unknown-size encoding so the
// media Clusters served afterwards fall inside it — the layout the WebM
// DASH spec requires and the only one ffmpeg's matroska demuxer decodes
// (known size: ghost stream + rc=183; unknown: rc=0; measured 2026-10-20).
// The Info/Tracks masters keep the C's fixed 8-byte known sizes.
func BuildInitSegment(p InitParams) ([]byte, error) { // port of mkv_build_init_segment (vod/mkv/mkv_builder.c:483)
	// The master8 closure below cannot return an error, so the codec and
	// media type are validated up front (the router mask already guarantees
	// this; the check keeps a programming error from emitting a corrupt
	// TrackEntry).
	if _, err := codecIDString(p.Track.MediaInfo.CodecID); err != nil {
		return nil, err
	}
	switch p.Track.MediaInfo.MediaType {
	case media.MediaTypeVideo, media.MediaTypeAudio:
	default:
		return nil, fmt.Errorf("webm: media type %d is not servable over WebM", uint32(p.Track.MediaInfo.MediaType))
	}
	buf := make([]byte, 0, 256)
	buf = append(buf, webmHeader...)
	buf = appendID(buf, idSegment)
	buf = append(buf, unknownSize8...)
	buf = writeInfo(buf, uint64(p.Track.MediaInfo.DurationMillis))
	buf = master8(buf, idTracks, func(buf []byte) []byte {
		buf, _ = writeTrack(buf, &p.Track, p.TrackUID)
		return buf
	})
	return buf, nil
}
