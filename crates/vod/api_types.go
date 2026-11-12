package vod

// Public DTOs (docs/api.md §3-§5).
//
// These are flat structs with JSON tags, deliberately not re-exports of
// internal/media: the wire and database representation is a contract of its own,
// so the internal model can change without breaking a media server. Nothing in
// this file has behaviour beyond the zero-value-safe Hooks helpers.

import (
	"errors"
	"net/http"
	"time"

	"github.com/kownip/vod/internal/transcode/spec"
	"github.com/kownip/vod/internal/verr"
)

// MediaInfo is one probed media item: container facts plus the track list a
// library page needs, keyed to the content version it was read from.
type MediaInfo struct {
	ID         string  `json:"id"`
	Container  string  `json:"container"` // "mp4", "matroska", "webm", "webvtt"
	Version    string  `json:"version"`   // File.Version() at probe time
	SizeBytes  int64   `json:"size_bytes"`
	DurationMS uint64  `json:"duration_ms"`
	BitrateBPS uint64  `json:"bitrate_bps"` // 0 if unknown
	Tracks     []Track `json:"tracks"`
	Extra      *Extra  `json:"extra,omitempty"` // Matroska and WebM only (never nil there); nil for MP4 and WebVTT
}

// Track is one elementary stream. Tracks are addressed by Number, not by a
// container id: Number is the per-type 1-based ordinal the URL grammar and
// Target use (v1, a2), while Index is the position in MediaInfo.Tracks and is
// only meaningful for one Version.
type Track struct {
	Index          int        `json:"index"`              // position in Tracks, stable per Version
	Number         int        `json:"number"`             // 1-based ordinal within Type; the v1/a2 number the URL grammar and Target use
	Type           TrackType  `json:"type"`               // "video" | "audio" | "subtitle"
	Codec          string     `json:"codec"`              // RFC 6381, e.g. "avc1.640028", "mp4a.40.2"; empty for subtitles (see SubtitleFormat)
	CodecName      string     `json:"codec_name"`         // "h264", "aac", "hevc", ...
	Language       string     `json:"language,omitempty"` // ISO 639-2
	Title          string     `json:"title,omitempty"`
	Default        bool       `json:"default"`
	Forced         bool       `json:"forced,omitempty"`          // subtitles: forced narrative track
	SubtitleFormat string     `json:"subtitle_format,omitempty"` // "webvtt", "srt", "ass", "pgs", ... (image-based formats are unservable until transcode)
	RawSubtitle    string     `json:"raw_subtitle,omitempty"`    // raw route beside the manifest, e.g. "sub-t1.sup" for an MKV PGS track (B4b); empty when there is none
	DurationMS     uint64     `json:"duration_ms"`
	BitrateBPS     uint64     `json:"bitrate_bps"`
	Video          *VideoInfo `json:"video,omitempty"` // Width, Height, FrameRate, HDR
	Audio          *AudioInfo `json:"audio,omitempty"` // Channels, SampleRate, Layout
}

// TrackType is the media type of a Track.
type TrackType string

const (
	TrackVideo    TrackType = "video"
	TrackAudio    TrackType = "audio"
	TrackSubtitle TrackType = "subtitle"
)

// VideoInfo is the video-specific half of a Track. The zero value means
// "unknown"; FrameRate is 0 for a variable or unknown rate.
type VideoInfo struct {
	Width     int     `json:"width"`
	Height    int     `json:"height"`
	FrameRate float64 `json:"frame_rate"`
	HDR       string  `json:"hdr"` // "" (SDR) | "hdr10" | "hlg" | "dolby_vision"
}

// AudioInfo is the audio-specific half of a Track.
type AudioInfo struct {
	Channels   int    `json:"channels"`
	SampleRate int    `json:"sample_rate"`
	Layout     string `json:"layout"` // "mono", "stereo", "5.1", ...
}

// Extra is the container metadata beyond the tracks: the Matroska Info strings,
// Tags, Chapters and Attachments (docs/api.md §3). Probe sets it for a Matroska
// or WebM file, where it is never nil (an empty Extra when the file has none).
// MP4 and WebVTT leave MediaInfo.Extra nil. Every field is omitted when empty.
type Extra struct {
	Title       string       `json:"title,omitempty"`       // Info Title
	MuxingApp   string       `json:"muxing_app,omitempty"`  // Info MuxingApp
	WritingApp  string       `json:"writing_app,omitempty"` // Info WritingApp
	DateUTC     string       `json:"date_utc,omitempty"`    // Info DateUTC, RFC 3339; empty if absent
	Tags        []Tag        `json:"tags,omitempty"`        // one entry per Tag with at least one SimpleTag
	Chapters    []Chapter    `json:"chapters,omitempty"`    // top-level chapters of every edition, in file order
	Attachments []Attachment `json:"attachments,omitempty"` // in file order; see ReadAttachment
}

// Tag is one Matroska Tag: the SimpleTags it carries and what they describe.
// TrackNumber is the Matroska TrackNumber (not Track.Number, which is the
// per-type ordinal); it is 0 when the tag is not about one track. That covers
// the whole file, and also chapter, edition and attachment targets, which
// TargetTypeValue tells apart. A tag that targets a track UID missing from the
// file's Tracks is dropped.
type Tag struct {
	TargetType      string      `json:"target_type,omitempty"`       // Targets/TargetType, e.g. "ALBUM", "TRACK"
	TargetTypeValue int         `json:"target_type_value,omitempty"` // Targets/TargetTypeValue; 50 (the spec default) when absent
	TrackNumber     int         `json:"track_number,omitempty"`      // Matroska TrackNumber, 0 = not one track
	Items           []SimpleTag `json:"items,omitempty"`
}

// SimpleTag is one name/value pair of a Tag. Language is empty when the file
// has no TagLanguage; Default is true unless the file says otherwise (the
// Matroska default). Children are the nested SimpleTags, up to 8 levels deep.
type SimpleTag struct {
	Name     string      `json:"name"`
	Value    string      `json:"value,omitempty"`
	Language string      `json:"language,omitempty"`
	Default  bool        `json:"default,omitempty"`
	Children []SimpleTag `json:"children,omitempty"`
}

// Chapter is one ChapterAtom. Times are in milliseconds (the Matroska
// nanoseconds, rounded down); EndMS is 0 when the file gives no end. Edition
// is the 1-based ordinal of the EditionEntry the chapter is in. Title and
// Language come from the chapter's first ChapterDisplay.
type Chapter struct {
	Edition  int       `json:"edition,omitempty"`
	UID      uint64    `json:"uid,omitempty"`
	StartMS  uint64    `json:"start_ms"`
	EndMS    uint64    `json:"end_ms,omitempty"`
	Title    string    `json:"title,omitempty"`
	Language string    `json:"language,omitempty"`
	Hidden   bool      `json:"hidden,omitempty"`
	Children []Chapter `json:"children,omitempty"`
}

// Attachment is one attached file. Index is its position in Extra.Attachments,
// the value ReadAttachment takes. SizeBytes and Offset describe the FileData
// payload: Offset is its absolute position in the file. Probe never reads the
// payload, so an attachment of any size costs the same to list.
type Attachment struct {
	Index       int    `json:"index"`
	Name        string `json:"name,omitempty"`
	MimeType    string `json:"mime_type,omitempty"`
	Description string `json:"description,omitempty"`
	SizeBytes   int64  `json:"size_bytes"`
	Offset      int64  `json:"offset"`
}

// Protocol is the streaming protocol a Target asks for.
type Protocol string

const (
	ProtocolHLS  Protocol = "hls"
	ProtocolDASH Protocol = "dash"
)

// Packager is the segment container a Target asks for.
type Packager string

const (
	PackagerMPEGTS Packager = "mpegts"
	PackagerFMP4   Packager = "fmp4"
	PackagerWebM   Packager = "webm"
)

// Mode distinguishes a remux (the track is copied into the container) from a
// transcode (the track is re-encoded, or drawn into the picture).
type Mode string

const (
	ModeRemux     Mode = "remux"
	ModeTranscode Mode = "transcode"
)

// Target is one way to serve an item: a protocol and packager, plus the track
// selection the media server made from MediaInfo before requesting the stream.
type Target struct {
	Protocol Protocol `json:"protocol"`
	Packager Packager `json:"packager"`

	// Track selection, made by the media server from MediaInfo before the
	// stream is requested (library page choice or saved preference). Numbers
	// are Track.Number. With all three zero, the manifest lists every track and
	// the container's own defaults apply.
	Video    int `json:"video,omitempty"`    // 0 = default video track
	Audio    int `json:"audio,omitempty"`    // 0 = default audio track
	Subtitle int `json:"subtitle,omitempty"` // 0 = no subtitle selected (none is the default)

	// OnlySelected true lists only the selected tracks; false makes the
	// selected tracks the defaults and keeps the rest listed so a player menu
	// can switch.
	OnlySelected bool `json:"only_selected,omitempty"`

	// Transcode, when non-nil, asks for a re-encoded stream (Mode
	// "transcode"). It requires Video > 0, and Audio == 0 then means "no
	// audio" rather than "default audio" (docs/plans/b6-transcoding.md D13).
	// The packager selects the HLS output container: mpegts or fmp4. Any
	// other protocol or packager (DASH, webm) is ErrUnsupportedFormat.
	Transcode *TranscodeSpec `json:"transcode,omitempty"`

	// AudioTranscode, when non-nil, converts the selected audio track and leaves
	// the video on the remux path (Mode "remux" for video and subtitles,
	// "transcode" for that audio). Use it when the client decodes the video but
	// not the audio (DTS or TrueHD in a browser). It is HLS with the fMP4
	// packager only, it cannot be combined with Transcode, and the manifest
	// lists the converted track as its own audio rendition. See docs/backlog.md
	// B7.
	AudioTranscode *AudioTranscodeSpec `json:"audio_transcode,omitempty"`
}

// AudioTranscodeSpec asks for one audio track converted to another codec. The
// media server chooses all three values from what the client decodes; vod does
// not see the client.
type AudioTranscodeSpec struct {
	// Codec is the output audio codec: "aac" or "eac3".
	Codec string `json:"codec"`
	// Channels is the output channel count, 1 to 6 (6 keeps 5.1).
	Channels int `json:"channels"`
	// BitrateBPS is the output bitrate. It must be a multiple of 1000 in
	// [32_000, 1_024_000], so that the URL token is canonical.
	BitrateBPS uint64 `json:"bitrate_bps"`
}

// TranscodeSpec asks for a re-encoded stream instead of a remux. The media
// server maps its quality names ("1080p", "720p", ...) to these numbers; vod
// hard-codes no presets beyond the bitrate default below.
type TranscodeSpec struct {
	// VideoCodec is the output video codec. "h264" is the only value this
	// build accepts (CapabilityEntry rows list what exists).
	VideoCodec string `json:"video_codec"`
	// MaxHeight caps the output height in pixels; 0 keeps the source height.
	// vod never upscales. When set it must be even and in [144, 4320].
	MaxHeight int `json:"max_height,omitempty"`
	// MaxBitrateBPS caps the video bitrate. 0 picks the default for the
	// output height (DefaultTranscodeBitrate). When set it must be a multiple
	// of 1000 in [100_000, 100_000_000], so that the URL token is canonical.
	MaxBitrateBPS uint64 `json:"max_bitrate_bps,omitempty"`
	// BurnSubtitle is the Track.Number of an image-based subtitle (PGS,
	// VobSub) drawn into the picture; 0 burns nothing.
	BurnSubtitle int `json:"burn_subtitle,omitempty"`
}

// DefaultTranscodeBitrate is the video bitrate used when MaxBitrateBPS is 0,
// by output height: <=480: 1_500_000; <=720: 4_000_000; <=1080: 8_000_000;
// above: 20_000_000.
func DefaultTranscodeBitrate(height int) uint64 {
	return spec.DefaultBitrate(height)
}

// Verdict answers whether (and how) a Target can serve an item, with one
// TrackVerdict per MediaInfo track.
type Verdict struct {
	OK     bool           `json:"ok"`
	Mode   Mode           `json:"mode"`   // meaningful only if OK
	Tracks []TrackVerdict `json:"tracks"` // one per MediaInfo track
}

// TrackVerdict says whether one track would appear in the manifest for the
// Target, and if not, why.
type TrackVerdict struct {
	Index  int    `json:"index"`
	Served bool   `json:"served"`
	Reason Reason `json:"reason,omitempty"` // set when !Served
	Mode   Mode   `json:"mode,omitempty"`   // set when Served: "remux" or "transcode"
	// BurnIn is set when the track is drawn into the video (a burned-in
	// image subtitle).
	BurnIn bool `json:"burn_in,omitempty"`
}

// Reason is a stable, machine-readable code. Image-based subtitles are refused
// with ReasonSubtitleImageBased for now; once transcode exists the same track
// can get a verdict of OK with Mode ModeTranscode (burned into the video).
type Reason string

const (
	ReasonCodecUnsupportedForTarget Reason = "codec_unsupported_for_target"
	ReasonNoAVTracks                Reason = "no_av_tracks"
	ReasonSubtitleOnly              Reason = "subtitle_only"
	ReasonSubtitleImageBased        Reason = "subtitle_image_based"
	ReasonContainerUnsupported      Reason = "container_unsupported"
	// ReasonTranscodeUnavailable: the engine has no ffmpeg, or the target has
	// no transcode.
	ReasonTranscodeUnavailable Reason = "transcode_unavailable"
	// ReasonHDRUnsupported: the source is HDR and this build has no tone
	// mapping.
	ReasonHDRUnsupported Reason = "hdr_tonemap_unsupported"
	// ReasonBurnInUnsupported: BurnSubtitle names a text or unknown format.
	ReasonBurnInUnsupported Reason = "burn_in_unsupported"
	// ReasonNotSelected: a transcode serves only the selected video and audio.
	ReasonNotSelected Reason = "not_selected"
)

// Capabilities advertises the (Target, codec) pairs this build can serve.
type Capabilities struct {
	Version   int                    `json:"version"` // bumped when the matrix changes
	Entries   []CapabilityEntry      `json:"entries"`
	Transcode *TranscodeCapabilities `json:"transcode,omitempty"`
}

// TranscodeCapabilities says which transcodes this engine can run. Nil when
// transcoding is disabled (no Options.Transcode.FFmpegPath).
type TranscodeCapabilities struct {
	Targets     []Target `json:"targets"`      // protocol+packager pairs, e.g. hls+mpegts and hls+fmp4
	VideoCodecs []string `json:"video_codecs"` // output, e.g. ["h264"]
	AudioCodecs []string `json:"audio_codecs"` // output, e.g. ["aac"]
	// AudioOnly lists the codecs Target.AudioTranscode can convert a track to,
	// on the same Targets: the audio is converted and the video is remuxed.
	AudioOnly []string `json:"audio_only,omitempty"`
	// AudioInputs lists the source audio codecs (container names such as
	// "eac3" or "dts") that AudioOnly can convert on this build: those the
	// installed ffmpeg can decode. A track in another codec is refused as
	// transcode_unavailable or codec_unsupported_for_target.
	AudioInputs []string `json:"audio_inputs,omitempty"`
	BurnIn      []string `json:"burn_in"`    // subtitle formats that can be burned in, e.g. ["pgs", "vobsub"]
	MaxHeight   int      `json:"max_height"` // 2160
	HDR         bool     `json:"hdr"`        // false: HDR sources are refused
	HWAccel     string   `json:"hwaccel"`    // the backend new streams use; "" = software
	// HWBackends is the hardware probe report (backlog B8); empty until the
	// background probe has finished or when hardware encoding is off.
	HWBackends []HWBackendStatus `json:"hw_backends,omitempty"`
	FFmpeg     string            `json:"ffmpeg"` // version line, for diagnostics
}

// CapabilityEntry is one row of the capability matrix.
type CapabilityEntry struct {
	Target Target `json:"target"`
	Codec  string `json:"codec"` // codec_name, e.g. "h264"
	Mode   Mode   `json:"mode"`
}

// Authorizer runs on every request the Handler serves, including segments,
// Range and HEAD. Return a non-nil error to refuse: ErrUnauthorized => 401,
// ErrForbidden => 403, ErrNotFound => 404, anything else => 500.
type Authorizer func(r *http.Request, id string) error

// Hooks report what vod did, for logging, metrics and later debugging. Optional;
// the zero value is a set of no-ops. Hooks never carry video bytes, request URLs
// with tokens, or storage URLs (those are credentials).
//
// Called synchronously after the work finished (after the response is written
// for OnRequest). Must return quickly and must not block; a panic in a hook is
// recovered and never fails the request.
type Hooks struct {
	OnRequest   func(RequestEvent)
	OnLoad      func(LoadEvent)
	OnTranscode func(TranscodeEvent)
}

// request delivers e to OnRequest. The engine fires hooks only through this
// helper, so the zero value and a panicking hook both stay safe.
func (h Hooks) request(e RequestEvent) {
	if h.OnRequest == nil {
		return
	}
	defer func() { _ = recover() }()
	h.OnRequest(e)
}

// load delivers e to OnLoad, with the same recovery contract as request.
func (h Hooks) load(e LoadEvent) {
	if h.OnLoad == nil {
		return
	}
	defer func() { _ = recover() }()
	h.OnLoad(e)
}

// transcode delivers e to OnTranscode, with the same recovery contract as
// request.
func (h Hooks) transcode(e TranscodeEvent) {
	if h.OnTranscode == nil {
		return
	}
	defer func() { _ = recover() }()
	h.OnTranscode(e)
}

// TranscodeEvent reports the life of one ffmpeg run. Every "start" is followed
// by exactly one "end" for the same RunID, including at Close. "reject" has no
// start or end. Events never carry URLs, paths or ffmpeg's stderr.
type TranscodeEvent struct {
	Kind         string // "start" | "end" | "reject"
	ID           string // item ID
	Stream       string // opaque stream key (hex); the same for every run of one stream
	Encoder      string // "start": "" = software, else the hardware backend this stream encodes with (fixed for the stream)
	RunID        uint64 // unique per run within the process; 0 for "reject"
	Spec         TranscodeSpec
	StartSegment int           // 1-based segment the run started at (wire numbering)
	Segments     int           // "end": segments the run finished
	Reason       string        // "end": "idle" | "seek" | "merged" | "ahead" | "evicted" | "finished" | "init" | "error" | "closed"; "reject": "busy"
	Duration     time.Duration // "end": process lifetime
	Err          error         // "end" with Reason "error": exit status and a short cause, or an init that differs from the pinned one (502 on the next segment); the run that produced an init and was stopped once it was pinned ends with Reason "init"
	Running      int           // runs alive after this event (lets moss show a gauge without counting)
}

// RequestEvent describes one served request.
type RequestEvent struct {
	ID      string // the item ID
	Kind    string // "master", "index", "iframes", "manifest", "init", "segment", "fragment", "subtitle", "subtitle_ass", "subtitle_pgs", "attachment"
	Segment int    // segment number for Kind "segment", else 0
	Status  int    // HTTP status written
	Bytes   int64  // body bytes written
	Range   bool   // request carried a Range header
	// StartMS, EndMS is the media time covered by a "segment"/"fragment"
	// response, else 0. Optional: lets the media server map a request to a
	// position; a rough signal only, players fetch ahead, so real watch time
	// comes from player heartbeats.
	StartMS, EndMS uint64
	Duration       time.Duration // total handler time
	Err            error         // set when Status >= 400 (a typed error where one applies) or when writing the body failed (the client went away)
}

// LoadEvent describes one metadata load. It fires only on a memory miss, never
// per request.
type LoadEvent struct {
	ID      string
	Version string // File.Version() the metadata belongs to
	// Source is "index" (database hit) or "parse" (read from the file: a full
	// cold parse for MKV, a metadata read for MP4).
	Source string
	// IndexSaved is set for a Source "parse" of an MKV with IndexDB set:
	// whether the save succeeded.
	IndexSaved  bool
	ReadAtCalls int   // File.ReadAt calls made by this load
	BytesRead   int64 // bytes read from the File by this load
	Duration    time.Duration
	Err         error
}

// The sentinels live in internal/verr so the request pipeline can match them
// with errors.Is without importing this package; these aliases are the public
// names (stage 6 Part C).
var (
	// ErrUnauthorized makes the Authorizer answer 401.
	ErrUnauthorized = verr.ErrUnauthorized
	// ErrForbidden makes the Authorizer answer 403.
	ErrForbidden = verr.ErrForbidden
	// ErrUnsupportedFormat reports a container the engine cannot read.
	ErrUnsupportedFormat = verr.ErrUnsupportedFormat
	// ErrUnsupportedCodec reports a codec the target cannot carry.
	ErrUnsupportedCodec = verr.ErrUnsupportedCodec
)

// ErrCloseTimeout reports that Engine.Close gave up waiting for in-flight
// leases or index writes at Options.CloseTimeout and force-closed the Files
// that were still held.
var ErrCloseTimeout = errors.New("vod: close timeout")
