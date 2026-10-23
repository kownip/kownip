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

// Mode distinguishes a remux (the current engine) from a transcode (reserved,
// never returned yet).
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
)

// Capabilities advertises the (Target, codec) pairs this build can serve.
type Capabilities struct {
	Version int               `json:"version"` // bumped when the matrix changes
	Entries []CapabilityEntry `json:"entries"`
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
	OnRequest func(RequestEvent)
	OnLoad    func(LoadEvent)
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

// RequestEvent describes one served request.
type RequestEvent struct {
	ID      string // the item ID
	Kind    string // "master", "index", "iframes", "manifest", "init", "segment", "fragment", "subtitle", "subtitle_ass", "attachment"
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
