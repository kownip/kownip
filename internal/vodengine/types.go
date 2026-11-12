package vodengine

// vod's public types, re-exported as aliases so moss code keeps writing
// vodengine.MediaInfo while *vod.Engine satisfies Engine directly. They used
// to be copies; aliases cannot drift from github.com/kownip/vod.

import "github.com/kownip/vod"

type (
	MediaInfo       = vod.MediaInfo
	Track           = vod.Track
	TrackType       = vod.TrackType
	VideoInfo       = vod.VideoInfo
	AudioInfo       = vod.AudioInfo
	Extra           = vod.Extra
	Protocol        = vod.Protocol
	Packager        = vod.Packager
	Mode            = vod.Mode
	Target          = vod.Target
	Verdict         = vod.Verdict
	TrackVerdict    = vod.TrackVerdict
	Reason          = vod.Reason
	Capabilities    = vod.Capabilities
	CapabilityEntry = vod.CapabilityEntry
	RequestEvent    = vod.RequestEvent
	LoadEvent       = vod.LoadEvent
	TranscodeEvent  = vod.TranscodeEvent

	// Transcoding: a Target may carry a TranscodeSpec, the engine advertises
	// TranscodeCapabilities and TranscodeOptions turns ffmpeg on.
	TranscodeSpec         = vod.TranscodeSpec
	AudioTranscodeSpec    = vod.AudioTranscodeSpec
	TranscodeCapabilities = vod.TranscodeCapabilities
	TranscodeOptions      = vod.TranscodeOptions
	HWBackendStatus       = vod.HWBackendStatus
	HWSettings            = vod.HWSettings

	// Source opens media items by ID; File is one opened item. moss implements
	// both (see internal/storage/local).
	Source = vod.Source
	File   = vod.File

	// Authorizer runs on every request the handler serves; Hooks report what
	// vod did.
	Authorizer = vod.Authorizer
	Hooks      = vod.Hooks
)

const (
	TrackVideo    = vod.TrackVideo
	TrackAudio    = vod.TrackAudio
	TrackSubtitle = vod.TrackSubtitle

	ProtocolHLS  = vod.ProtocolHLS
	ProtocolDASH = vod.ProtocolDASH

	PackagerMPEGTS = vod.PackagerMPEGTS
	PackagerFMP4   = vod.PackagerFMP4
	PackagerWebM   = vod.PackagerWebM

	ModeRemux     = vod.ModeRemux
	ModeTranscode = vod.ModeTranscode

	ReasonCodecUnsupportedForTarget = vod.ReasonCodecUnsupportedForTarget
	ReasonNoAVTracks                = vod.ReasonNoAVTracks
	ReasonSubtitleOnly              = vod.ReasonSubtitleOnly
	ReasonSubtitleImageBased        = vod.ReasonSubtitleImageBased
	ReasonContainerUnsupported      = vod.ReasonContainerUnsupported
	ReasonTranscodeUnavailable      = vod.ReasonTranscodeUnavailable
	ReasonHDRUnsupported            = vod.ReasonHDRUnsupported
	ReasonBurnInUnsupported         = vod.ReasonBurnInUnsupported
	ReasonNotSelected               = vod.ReasonNotSelected
)

// The error values are vod's own, so errors.Is matches across the boundary.
var (
	ErrNotFound          = vod.ErrNotFound
	ErrUnauthorized      = vod.ErrUnauthorized
	ErrForbidden         = vod.ErrForbidden
	ErrUnsupportedFormat = vod.ErrUnsupportedFormat
	ErrUnsupportedCodec  = vod.ErrUnsupportedCodec
)
