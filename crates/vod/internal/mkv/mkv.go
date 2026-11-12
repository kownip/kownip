// Package mkv reads Matroska files: layout, tracks, cues and clusters.
//
// Port of vod/mkv/mkv_format.c (2251 lines) + mkv_defs.{h,c}. The reference
// reader is dead code upstream (Matroska input is disabled in the shipped
// module; CONTEXT.md §0), unfuzzed and unvalidated — and wrong in one place
// (deviation D1, PLAN.md §9), which this port deliberately does not copy.
//
// File layout recap (mkv_format.c:472-558, 561-690):
//
//	EBML header (doctype matroska|webm) | Segment (known size REQUIRED)
//	SeekHead -> Info / Tracks / Cues positions (Segment-relative, sorted)
//	Clusters: Timecode + SimpleBlock / BlockGroup(Block + ReferenceBlock)
package mkv

import (
	"errors"

	"github.com/kownip/vod/internal/media"
)

// Status errors. The reference returns VOD_BAD_DATA (→ HTTP 404 in the
// module's mapping) for every corrupt-input case below; VOD_BAD_REQUEST only
// for limit overruns that are the request's fault (track count, read size).
var (
	// ErrBadData ports VOD_BAD_DATA.
	ErrBadData = errors.New("mkv: bad data")
	// ErrBadRequest ports VOD_BAD_REQUEST.
	ErrBadRequest = errors.New("mkv: bad request")
	// ErrUnknownSegmentSize is the reference's unknown-Segment-size rejection
	// ("mkv_get_file_layout: segment size is unknown", mkv_format.c:520-525).
	// It is retained for compatibility but no longer returned (backlog G6:
	// an unknown Segment size now means "to end of file").
	ErrUnknownSegmentSize = errors.New("mkv_get_file_layout: segment size is unknown")
)

// Element ids (vod/mkv/mkv_defs.h:12-76).
const (
	IDSeekID       = 0x53AB
	IDSeekPosition = 0x53AC
	IDSeekEntry    = 0x4DBB
	IDSeekHead     = 0x114D9B74

	IDTimecodeScale = 0x2AD7B1
	IDDuration      = 0x4489

	IDVideoPixelWidth  = 0xB0
	IDVideoPixelHeight = 0xBA
	IDVideoColour      = 0x55B0
	// IDVideoTransferCharacteristics is the Matroska Colour child Probe maps to
	// the DTO's HDR (16 => hdr10, 18 => hlg).
	IDVideoTransferCharacteristics = 0x55BA

	IDAudioSamplingFreq = 0xB5
	IDAudioBitDepth     = 0x6264
	IDAudioChannels     = 0x9F

	IDTrackNumber          = 0xD7
	IDTrackUID             = 0x73C5
	IDTrackType            = 0x83
	IDTrackVideo           = 0xE0
	IDTrackAudio           = 0xE1
	IDTrackCodecID         = 0x86
	IDTrackCodecPrivate    = 0x63A2
	IDTrackDefaultDuration = 0x23E383
	IDTrackEntry           = 0xAE
	IDTrackCodecDelay      = 0x56AA
	IDTrackLanguage        = 0x22B59C
	IDTrackName            = 0x536E
	IDTrackFlagDefault     = 0x88
	IDTrackFlagForced      = 0x55AA

	IDCueTime             = 0xB3
	IDCueTrackPositions   = 0xB7
	IDCueTrack            = 0xF7
	IDCueClusterPosition  = 0xF1
	IDCueRelativePosition = 0xF0
	IDCuePoint            = 0xBB

	IDClusterTimecode = 0xE7
	IDSimpleBlock     = 0xA3
	IDBlockGroup      = 0xA0
	IDBlock           = 0xA1
	IDReferenceBlock  = 0xFB
	// IDBlockDuration is the BlockGroup's duration in TimecodeScale units
	// (task B1a). Subtitle blocks carry their own duration here; a
	// SimpleBlock has no duration element.
	IDBlockDuration = 0x9B
	IDCluster       = 0x1F43B675

	IDSegment = 0x18538067
	IDInfo    = 0x1549A966
	IDTracks  = 0x1654AE6B
	IDCues    = 0x1C53BB6B

	// Probe-only elements (task B1, extras.go). None of them is read on the
	// serving path.
	IDEBML = 0x1A45DFA3

	IDTitle       = 0x7BA9
	IDMuxingApp   = 0x4D80
	IDWritingApp  = 0x5741
	IDDateUTC     = 0x4461
	IDTags        = 0x1254C367
	IDTag         = 0x7373
	IDTargets     = 0x63C0
	IDTargetType  = 0x63CA
	IDTargetValue = 0x68CA
	IDTagTrackUID = 0x63C5
	IDSimpleTag   = 0x67C8
	IDTagName     = 0x45A3
	IDTagString   = 0x4487
	IDTagLanguage = 0x447A
	IDTagDefault  = 0x4484

	IDChapters       = 0x1043A770
	IDEditionEntry   = 0x45B9
	IDChapterAtom    = 0xB6
	IDChapterUID     = 0x73C4
	IDChapterStart   = 0x91
	IDChapterEnd     = 0x92
	IDChapterHidden  = 0x98
	IDChapterDisplay = 0x80
	IDChapString     = 0x85
	IDChapLanguage   = 0x437C

	IDAttachments     = 0x1941A469
	IDAttachedFile    = 0x61A7
	IDFileDescription = 0x467E
	IDFileName        = 0x466E
	IDFileMediaType   = 0x4660
	IDFileData        = 0x465C
)

// Track types (vod/mkv/mkv_defs.h:81-84).
const (
	TrackTypeVideo    = 0x1
	TrackTypeAudio    = 0x2
	TrackTypeSubtitle = 0x11
)

// 4CC formats, little-endian wire values (vod/mp4/mp4_defs.h:67-88).
const (
	FormatAVC1 = 0x31637661
	FormatHVC1 = 0x31637668
	FormatMP4A = 0x6134706d
	FormatAC3  = 0x332D6361
	FormatEAC3 = 0x332D6365
	FormatOpus = 0x7375704F
	FormatFLAC = 0x43614C66
)

// CodecType ports mkv_codec_type_t (vod/mkv/mkv_defs.h:87-92): one row of the
// Matroska-CodecID → codec_id/4CC table (vod/mkv/mkv_defs.c:6-25).
type CodecType struct {
	MKVCodecID        string
	Codec             media.CodecID
	Format            uint32
	ExtraDataRequired bool
}

// CodecTypes ports mkv_codec_types[] (vod/mkv/mkv_defs.c:6-25).
var CodecTypes = []CodecType{
	{`V_MPEG4/ISO/AVC`, media.CodecAVC, FormatAVC1, true},
	{`V_MPEGH/ISO/HEVC`, media.CodecHEVC, FormatHVC1, true},
	{`V_VP8`, media.CodecVP8, 0, false},
	{`V_VP9`, media.CodecVP9, 0, false},
	{`V_AV1`, media.CodecAV1, 0, false},

	{`A_AAC`, media.CodecAAC, FormatMP4A, true},
	{`A_MPEG/L3`, media.CodecMP3, FormatMP4A, false},
	{`A_VORBIS`, media.CodecVorbis, 0, true},
	{`A_OPUS`, media.CodecOpus, FormatOpus, true},
	{`A_AC3`, media.CodecAC3, FormatAC3, false},
	{`A_EAC3`, media.CodecEAC3, FormatEAC3, false},
	{`A_DTS`, media.CodecDTS, FormatMP4A, false},
	{`A_FLAC`, media.CodecFLAC, FormatFLAC, true},

	// Recognised-only audio (not in the reference table): Probe lists the
	// track and the audio-only transcode converts it. Format 0 and no
	// extra data: nothing here is packaged.
	{`A_TRUEHD`, media.CodecTrueHD, 0, false},
	{`A_PCM/INT/LIT`, media.CodecPCM, 0, false},
	{`A_PCM/INT/BIG`, media.CodecPCM, 0, false},
	{`A_PCM/FLOAT/IEEE`, media.CodecPCM, 0, false},
	{`A_ALAC`, media.CodecALAC, 0, false},
	{`A_MPEG/L2`, media.CodecMP2, 0, false},

	// Subtitle tracks (task B1a). Format 0: no ISO sample entry is written
	// for them in this phase. Text formats are converted to WebVTT documents;
	// the image formats are recognised only so Probe can list them and
	// CanServe can refuse them (design: no OCR, no burn-in).
	{`S_TEXT/UTF8`, media.CodecSRT, 0, false},
	{`S_TEXT/ASS`, media.CodecASS, 0, false},
	{`S_TEXT/SSA`, media.CodecSSA, 0, false},
	{`S_TEXT/WEBVTT`, media.CodecWebVTT, 0, false},
	// Matroska's WebVTT-in-Matroska codec IDs (the muxing guidelines' and
	// ffmpeg's spelling). All four carry WebVTT cue payloads.
	{`D_WEBVTT/SUBTITLES`, media.CodecWebVTT, 0, false},
	{`D_WEBVTT/CAPTIONS`, media.CodecWebVTT, 0, false},
	{`D_WEBVTT/DESCRIPTIONS`, media.CodecWebVTT, 0, false},
	{`D_WEBVTT/METADATA`, media.CodecWebVTT, 0, false},
	{`S_HDMV/PGS`, media.CodecPGS, 0, false},
	{`S_VOBSUB`, media.CodecVobSub, 0, false},
	{`S_DVBSUB`, media.CodecDVBSub, 0, false},
}

// LookupCodec finds the codec row for a Matroska CodecID, or nil (unknown
// tracks are dropped, not errors — mkv_format.c:821-827).
func LookupCodec(id []byte) *CodecType {
	for i := range CodecTypes {
		if CodecTypes[i].MKVCodecID == string(id) {
			return &CodecTypes[i]
		}
	}
	return nil
}

// Tuning constants (vod/mkv/mkv_format.c:9-31).
const (
	maxGOPFrames = 600 // MAX_GOP_FRAMES: 10s GOP at 60fps
	maxLaces     = 256 // MAX_LACES: the count is stored in one byte

	// readFramesExtraSize ports READ_FRAMES_EXTRA_SIZE (mkv_format.c:31): the
	// worst-case headers of the next cluster. It is the extra read when every
	// required track appeared in the Cues index (mkv_format.c:1170-1175).
	readFramesExtraSize = 51

	// maxSubtitleBlocks bounds the per-track subtitle block table (task B1a).
	// Beyond it the reader stops recording and marks the track truncated; the
	// engine then refuses to build a partial document. It matches the
	// extractor's cue cap.
	maxSubtitleBlocks = 20000

	// maxSubtitlePayloadBytes caps the cue payload bytes the reader copies out
	// of the frame window for text subtitle tracks (task B1c). It matches the
	// design's 16 MiB per-track extraction cap; beyond it the track is marked
	// truncated and the engine drops it.
	maxSubtitlePayloadBytes = 16 << 20
)

// NanosPerSec ports NANOS_PER_SEC (vod/mkv/mkv_defs.h:7).
const NanosPerSec = 1000000000
