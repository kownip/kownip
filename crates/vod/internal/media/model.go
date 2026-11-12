// Package media holds the data model and the contracts shared by every stage of
// the pipeline: demuxers produce a frame table, the segmenter turns it into
// ranges, writers consume frames through a reader.
//
// This is a port of the reference's data model — see CONTEXT.md §2. Field order
// and integer widths mirror the C so layout arithmetic ports literally:
//
//	media_info_t     vod/media_format.h:235
//	media_track_t    vod/media_format.h:293
//	input_frame_t    vod/media_format.h:266
//	media_range_t    vod/media_format.h:174
//	media_clip_timing_t  vod/media_set.h:88
//
// Anything that deviates from the C is marked "Deviation".
package media

// CodecID mirrors the VOD_CODEC_ID_* enum (vod/media_format.h:126-154).
//
// The ORDER is load-bearing: the reference builds codec bitmasks as
// 1 << (codec_id - 1), so reordering these silently changes every request's
// accepted-codec mask.
type CodecID uint32

const (
	CodecInvalid CodecID = iota
	CodecAVC             // VOD_CODEC_ID_VIDEO
	CodecHEVC
	CodecVP8
	CodecVP9
	CodecAV1
	CodecAAC // VOD_CODEC_ID_AUDIO
	CodecAC3
	CodecEAC3
	CodecMP3
	CodecDTS
	CodecVorbis
	CodecOpus
	CodecVolumeMap
	CodecFLAC
	CodecWebVTT // VOD_CODEC_ID_SUBTITLE

	// Subtitle codecs (task B1a). They sit after CodecWebVTT so every
	// existing codec's bit position — and therefore every request's
	// accepted-codec mask — is unchanged. Only the text ones can be served
	// (as WebVTT renditions in phase B1b); the image ones are recognised so
	// Probe can list them and CanServe can refuse them as image based.
	CodecSRT
	CodecASS
	CodecSSA
	CodecMovText
	CodecPGS
	CodecVobSub
	CodecDVBSub

	// Task B1c: ISO BMFF text tracks that Probe must list but this build
	// cannot convert yet. Appended after the image formats so every existing
	// codec's bit position (and every request's accepted-codec mask) is
	// unchanged.
	CodecTTML   // stpp (TTML in MP4)
	CodecCEA608 // c608 / c708 closed captions

	// Recognised-only audio codecs: Probe lists them and the audio-only
	// transcode converts them to AAC, but no target packages them (no
	// supported-codec mask includes them, so a remux never carries them).
	// Appended last so every existing codec's bit position is unchanged.
	CodecTrueHD
	CodecPCM // every PCM flavour; the sample format is not modelled
	CodecALAC
	CodecMP2
)

// CodecFlag ports VOD_CODEC_FLAG (vod/media_format.h:121).
func CodecFlag(c CodecID) uint64 { return 1 << (uint64(c) - 1) }

// CodecInMask ports vod_codec_in_mask (vod/media_format.h:123).
func CodecInMask(c CodecID, mask uint64) bool {
	return mask&(1<<(uint64(c)-1)) != 0
}

// MediaType mirrors MEDIA_TYPE_* (vod/common.h:367-371).
type MediaType uint32

const (
	MediaTypeVideo MediaType = iota
	MediaTypeAudio
	MediaTypeSubtitle
	MediaTypeCount
	MediaTypeNone
)

// FormatID mirrors FORMAT_ID_* (vod/media_format.h:156-162).
type FormatID uint32

const (
	FormatIDMP4 FormatID = iota
	FormatIDMKV
	FormatIDWebVTT
	FormatIDCAP
	FormatIDDFXP
)

// TrackMask is the reference's track_mask_t: a bitmap indexed by track index
// within a media type.
type TrackMask = [MaxTrackCount / 64]uint64

func TrackMaskSetAll(m *TrackMask) {
	for i := range m {
		m[i] = ^uint64(0)
	}
}

func TrackMaskIsBitSet(m *TrackMask, bit uint32) bool {
	return m[bit/64]&(1<<(bit%64)) != 0
}

func TrackMaskSetBit(m *TrackMask, bit uint32) {
	m[bit/64] |= 1 << (bit % 64)
}

// Limit constants. Sources cited so drift is detectable by re-reading the C.
const (
	MaxTrackCount       = 64               // vod/media_format.h:32
	MaxTrackIndex       = 2                // MAX_TRACK_INDEX_LEN
	MaxFrameSize        = 10 * 1024 * 1024 // vod/media_format.h:24
	MaxDurationSec      = 1_000_000        // vod/media_format.h:35
	MaxClipDuration     = 90_000_000       // 25h  (vod/media_format.h:36)
	MaxSequenceDuration = 864_000_000      // 10d  (vod/media_format.h:37)

	MinSegmentDuration = 500     // vod/segmenter.h:11
	MaxSegmentDuration = 600_000 // vod/segmenter.h:12

	HLSTimescale  = 90_000 // vod/hls/hls_muxer.h:13
	DASHTimescale = 90_000 // vod/dash/dash_packager.h:10

	MaxMoovStartReads = 4 // vod/mp4/mp4_format.c:6

	// BufferPaddingSize is VOD_BUFFER_PADDING_SIZE with FFmpeg: 32 bytes
	// (vod/common.h:122, AV_INPUT_BUFFER_PADDING_SIZE). Parsers may read past
	// the end of a frame into this slack.
	BufferPaddingSize = 32
)

// Parse flags: vod/media_format.h:46-74. Values are the wire contract for the
// request descriptors; the encrypted request variants differ only in these.
const (
	ParseFlagCodecName        uint32 = 0x00000001
	ParseFlagExtraData        uint32 = 0x00000002
	ParseFlagExtraDataSize    uint32 = 0x00000004
	ParseFlagExtraDataParse   uint32 = 0x00000008
	ParseFlagSaveRawAtoms     uint32 = 0x00000010 // mp4: keep the original stsd
	ParseFlagEditList         uint32 = 0x00000020
	ParseFlagHdlrName         uint32 = 0x00000040
	ParseFlagUdtaName         uint32 = 0x00000080
	ParseFlagCodecTransferChr uint32 = 0x00000100

	ParseFlagFramesDuration    uint32 = 0x00010000
	ParseFlagFramesPTSDelay    uint32 = 0x00020000
	ParseFlagFramesSize        uint32 = 0x00040000
	ParseFlagFramesOffset      uint32 = 0x00080000
	ParseFlagFramesIsKey       uint32 = 0x00100000
	ParseFlagDurationLimits    uint32 = 0x00200000
	ParseFlagTotalSizeEstimate uint32 = 0x00400000
	ParseFlagRelativeTimestmps uint32 = 0x00800000 // relative to segment
	ParseFlagInitialPTSDelay   uint32 = 0x01000000
	ParseFlagKeyFrameBitrate   uint32 = 0x02000000

	ParseFlagFramesAll = ParseFlagFramesDuration | ParseFlagFramesPTSDelay |
		ParseFlagFramesSize | ParseFlagFramesOffset | ParseFlagFramesIsKey
	ParseFlagFramesAllExceptOffsets = ParseFlagFramesDuration |
		ParseFlagFramesPTSDelay | ParseFlagFramesSize | ParseFlagFramesIsKey
	ParseFlagParsedExtraData            = ParseFlagExtraDataParse | ParseFlagExtraData
	ParseFlagParsedExtraDataSize        = ParseFlagExtraDataParse | ParseFlagExtraDataSize
	ParseFlagDurationLimitsAndTotalSize = ParseFlagDurationLimits |
		ParseFlagTotalSizeEstimate
	ParseBasicMetadataOnly uint32 = 0
)

// Frame ports input_frame_t (vod/media_format.h:266): 5 integers per frame,
// which is why the reference goes to such lengths to avoid materialising them.
type Frame struct {
	// Offset is a byte offset into the source for MP4, but a pointer into the
	// already-parsed buffer for MKV (mkv_format.c:1836 stores
	// (uintptr_t)context->cur_pos). Frame sources must treat the two cases.
	Offset   uint64
	Size     uint32
	KeyFrame uint32 // 1 for a key frame; also reused as a chunk index in MP4 stsc parsing
	Duration uint32 // in the track's media timescale
	PTSDelay uint32 // pts - dts, non-negative after the demuxer's normalisation
}

// VideoInfo ports video_media_info_t (vod/media_format.h:203-216).
type VideoInfo struct {
	Width, Height       uint16
	NALPacketSizeLength uint32
	InitialPTSDelay     uint32
	KeyFrameBitrate     uint32
	TransferChr         uint8
	DoviProfile         uint8
	DoviLevel           uint8

	// ColourTransfer is the container's own transfer_characteristics when it
	// is carried outside the bitstream (Matroska Colour, 0x55B0 > TransferCharacteristics 0x55BA) and is used
	// only by Probe. It is deliberately separate from TransferChr: the HLS
	// VIDEO-RANGE builder reads TransferChr, and populating it from Matroska
	// Colour would change existing master playlists.
	ColourTransfer uint8
}

// AudioInfo ports audio_media_info_t (vod/media_format.h:218-226).
type AudioInfo struct {
	ObjectTypeID  uint8
	Channels      uint16
	ChannelLayout uint64
	BitsPerSample uint16
	PacketSize    uint16
	SampleRate    uint32
}

// LanguageID is the reference's language_id_t (vod/language_code.h).
type LanguageID uint32

// Tags ports media_tags_t (vod/media_format.h:228-233).
type Tags struct {
	Language  LanguageID
	LangStr   string // RFC 5646 name
	Label     string
	IsDefault bool

	// Title is the container's own track title, set only when the container
	// actually carried one (Matroska TrackName). Label stays the manifest
	// label and keeps its language fallback, so Probe can report a title
	// without exposing the fallback as one.
	Title string
}

// MediaInfo ports media_info_t (vod/media_format.h:235-258).
type MediaInfo struct {
	MediaType       MediaType
	Format          uint32 // 4CC, little-endian in the file (mp4) — see CONTEXT.md §2.3
	TrackID         uint32
	Timescale       uint32
	FramesTimescale uint32

	FullDuration     uint64
	Duration         uint64
	DurationMillis   uint32
	Bitrate          uint32
	AvgBitrate       uint32
	MinFrameDuration uint32 // video only

	CodecID   CodecID
	CodecName string // RFC 6381, e.g. avc1.64001f
	ExtraData []byte // avcC / hvcC / AudioSpecificConfig / OpusHead

	// Temporary during parsing (the C keeps them in the same struct).
	EmptyDuration int64
	StartTime     int64
	CodecDelay    uint64

	Tags  Tags
	Video *VideoInfo // exactly one of Video/Audio is set
	Audio *AudioInfo
}

// SubtitleBlock is one container subtitle block: the payload range in the
// source file plus its media time. Subtitle blocks carry their own start
// (the block timecode) and, in Matroska, an optional BlockDuration; unlike
// audio/video frames they have no decode-order or GOP semantics, and the
// generic Frame table — whose start is implied by the running sum of
// durations — cannot represent a gap between cues without losing the cue end.
type SubtitleBlock struct {
	Offset     uint64
	Size       uint32
	StartMS    uint32
	DurationMS uint32 // 0 when the container carried no duration
}

// Track ports media_track_t (vod/media_format.h:293-311).
//
// Deviation: the C holds frames as a linked list of frame_list_part_t arrays
// (frame_list_part_t, media_format.h:276) so a range-limited parse can be
// appended to while it continues. Go keeps one slice plus the range bounds that
// matter downstream; ClipTo preserves the "this part ends here" semantics.
type Track struct {
	MediaInfo MediaInfo
	URI       string
	Index     uint32 // index within its media type

	// ContainerIndex is the track's 0-based position among ALL tracks in the
	// file, counting the tracks vod drops (unsupported codecs, masks, clip
	// bounds). ffmpeg maps streams by this absolute position, never by Index
	// (docs/plans/b6-transcoding.md D7), so a transcode passes it as
	// -map 0:<ContainerIndex>. The MP4 reader sets it in trak order, the MKV
	// reader in TrackEntry order.
	ContainerIndex int

	// Forced is the container's forced-narrative flag (Matroska
	// TrackFlagForced, 0x55AA). ISO BMFF has no model flag: ffmpeg writes a
	// urn:mpeg:dash:role "forced-subtitle" kind box, which this build does not
	// map (task B1c), so an MP4 forced track reports Forced=false.
	Forced bool

	// SubtitleBlocks is the per-block table of a subtitle track (task B1a):
	// payload range plus start/duration. Frames stays empty for subtitle
	// tracks. Truncated reports that the reader stopped recording blocks at
	// its hard cap, so the extractor must not build a partial document.
	SubtitleBlocks    []SubtitleBlock
	SubtitleTruncated bool
	// SubtitlePayloads optionally carries the block payloads alongside the
	// table: the Matroska streaming parse copies them out of the frame window
	// it already reads, so converting the cues costs no extra ReadAt (task
	// B1c). It is parallel to SubtitleBlocks and nil when the reader did not
	// capture them (ISO BMFF, or a track over the payload cap). The engine
	// clears it after conversion; it is deliberately not part of the index
	// blob (a warm start carries the converted documents instead).
	SubtitlePayloads [][]byte

	Frames              []Frame
	FrameCount          uint32
	KeyFrameCount       uint32
	TotalFramesSize     uint64
	TotalFramesDuration uint64

	FirstFrameIndex      uint32
	FirstFrameTimeOffset uint64
	ClipStartTime        int64
	OriginalClipTime     int64
	ClipFromFrameOffset  int32
	ClipTo               uint32 // UINT_MAX when unbounded

	// RawStsd is the source's stsd atom, copied verbatim when
	// ParseFlagSaveRawAtoms is set (RTA_STSD, media_format.h:164-168); the init
	// segment reuses it byte-for-byte so MP4 sources produce byte-identical
	// init segments.
	RawStsd []byte
}

// TrackArray ports media_track_array_t (vod/media_format.h:313-318).
type TrackArray struct {
	Tracks          []Track
	TrackCount      [MediaTypeCount]uint32
	TotalTrackCount uint32
}

// Range ports media_range_t (vod/media_format.h:174-179).
type Range struct {
	Start, End       uint64 // relative to ClipFrom, in Timescale units
	Timescale        uint32
	OriginalClipTime int64
}

// ParseParams ports media_parse_params_t (vod/media_format.h:181-192).
type ParseParams struct {
	RequiredTracksMask *[MediaTypeCount]TrackMask
	LangsMask          *uint64
	ClipFrom, ClipTo   uint32
	Range              *Range
	MaxFrameCount      uint32
	MaxFramesSize      uint64
	ParseType          uint32
	CodecsMask         uint64
}

// ClipTiming ports media_clip_timing_t (vod/media_set.h:88-99): the master
// timeline, in milliseconds.
type ClipTiming struct {
	Durations                   []uint32 // per-clip durations (ms)
	Times                       []uint64 // per-clip start times (ms)
	OriginalTimes               []uint64
	SegmentBaseTime             uint64 // time of segment 0, or SegmentBaseTimeRelative
	TotalDuration               uint64
	FirstTime                   uint64
	OriginalFirstTime           uint64
	FirstClipStartOffset        uint64
	FirstSegmentAlignmentOffset uint32
}

// SegmentBaseTimeRelative mirrors SEGMENT_BASE_TIME_RELATIVE (vod/segmenter.h).
const SegmentBaseTimeRelative = ^uint64(0)

// UINT_MAX equivalents used by the reference for "unbounded".
const (
	UnboundedClipTo   uint32 = ^uint32(0)
	UnboundedRangeEnd uint64 = ^uint64(0)
)

// Clip ports media_clip_t (vod/media_clip.h) at the level we need: a chunk of
// one source file. The reference's full model (filters, generators, dynamic
// clips) is out of scope — see CONTEXT.md §8.
type Clip struct {
	// Source is the file this clip reads from.
	URI string
	// Tracks are the tracks this clip contributes, already filtered for the
	// request (media_set.filtered_tracks in the C).
	Tracks []Track
	// Timing carries the clip's slice of the master timeline.
	Duration uint32 // ms
	Time     uint64 // ms
}

// Sequence ports the reference's notion of "clips played one after another"
// (README: sequence = a set of clips played in order; a set = several sequences
// played together as an adaptive set). For a single-file asset there is exactly
// one of each, but the shape is kept so ABR and playlists stay addable
// (CONTEXT.md §8.3).
type Sequence struct {
	Index      uint32
	ID         string
	Clips      []Clip
	Tags       Tags
	Bitrate    [MediaTypeCount]uint32
	AvgBitrate [MediaTypeCount]uint32
}

// MediaSet ports media_set_t (vod/media_set.h:106-160) reduced to what a
// single-file VOD request needs.
type MediaSet struct {
	SequenceCount uint32
	Sequences     []Sequence
	ClipCount     uint32
	Timing        ClipTiming
	Type          MediaSetType

	// UseDiscontinuity means segment numbering restarts per clip and each clip
	// gets its own init segment (CONTEXT.md §8.3). Always false for a
	// single-file asset, but it changes URL shapes, so it is carried explicitly.
	UseDiscontinuity bool

	TrackCount      [MediaTypeCount]uint32
	TotalTrackCount uint32
	Tracks          []Track // flattened, filtered tracks for this request
}

// MediaSetType ports MEDIA_SET_VOD / MEDIA_SET_LIVE (vod/media_set.h).
type MediaSetType uint32

const (
	MediaSetVOD MediaSetType = iota
	MediaSetLive
)

// TrackMaskGetSetBits ports vod_get_number_of_set_bits_in_mask, used to report
// how many tracks a request selected.
func TrackMaskGetSetBits(m *TrackMask) uint32 {
	var n uint32
	for _, w := range m {
		for ; w != 0; w &= w - 1 {
			n++
		}
	}
	return n
}
