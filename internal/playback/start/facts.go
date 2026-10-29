package start

import "github.com/kownip/moss/internal/vodengine"

// videoFacts describes the source video track with the given per-type number,
// or nil when there is no such track.
func videoFacts(info *vodengine.MediaInfo, number int) *VideoFacts {
	t := findTrack(info, vodengine.TrackVideo, number)
	if t == nil {
		return nil
	}
	f := &VideoFacts{Codec: t.CodecName}
	if t.Video != nil {
		f.Width, f.Height = t.Video.Width, t.Video.Height
	}
	return f
}

// audioFacts describes the chosen audio track, or nil when there is none. A
// transcode with no audio carries number 0, which finds no track.
func audioFacts(info *vodengine.MediaInfo, number int) *AudioFacts {
	t := findTrack(info, vodengine.TrackAudio, number)
	if t == nil {
		return nil
	}
	f := &AudioFacts{Codec: t.CodecName, Language: t.Language}
	if t.Audio != nil {
		f.Channels = t.Audio.Channels
	}
	return f
}

// outputFacts describes what a transcode produces. MaxHeight is the cap in
// effect: the requested one, or the source height when none was asked, and
// never above the source because vod does not upscale. BitrateBPS is the
// requested cap only; the engine's default is not exposed here, so it stays 0.
func outputFacts(spec *vodengine.TranscodeSpec, video *VideoFacts) *OutputFacts {
	if spec == nil {
		return nil
	}
	height := 0
	if video != nil {
		height = video.Height
	}
	if spec.MaxHeight > 0 && (height == 0 || spec.MaxHeight < height) {
		height = spec.MaxHeight
	}
	return &OutputFacts{
		VideoCodec: spec.VideoCodec,
		MaxHeight:  height,
		BitrateBPS: int64(spec.MaxBitrateBPS),
	}
}

// findTrack returns the track of the type with the given per-type number, or
// nil when no track has it.
func findTrack(info *vodengine.MediaInfo, typ vodengine.TrackType, number int) *vodengine.Track {
	for i := range info.Tracks {
		t := &info.Tracks[i]
		if t.Type == typ && t.Number == number {
			return t
		}
	}
	return nil
}
