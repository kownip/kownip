package mkv

import (
	"github.com/kownip/vod/internal/codec"
	"github.com/kownip/vod/internal/media"
)

// DeriveDTS fills a DTS track's audio parameters from the bytes of its first
// frame (Task A3).
//
// ffmpeg's Matroska muxer writes no CodecPrivate for A_DTS. The container's
// Audio element normally declares the rate and channels (which stay
// authoritative), but some muxers omit them, and the bit rate is never in the
// container. Every core frame repeats this header, so the first frame is
// enough. A frame that is not a core frame leaves the track untouched: the
// track is still servable through the mp4a/esds sample entry.
func DeriveDTS(t *media.Track, frame []byte) {
	if t.MediaInfo.CodecID != media.CodecDTS || t.MediaInfo.Audio == nil {
		return
	}
	h, err := codec.ParseDTSCoreHeader(frame)
	if err != nil {
		return
	}
	if t.MediaInfo.Audio.SampleRate == 0 {
		t.MediaInfo.Audio.SampleRate = h.SampleRate
	}
	if t.MediaInfo.Audio.Channels == 0 {
		t.MediaInfo.Audio.Channels = h.Channels
	}
	if t.MediaInfo.Bitrate == 0 {
		t.MediaInfo.Bitrate = h.BitRate
	}
}

// deriveDTS is the in-memory form used by tests and whole-window callers:
// the first frame is located inside window (whose first byte is at absolute
// offset windowBase).
func deriveDTS(t *media.Track, window []byte, windowBase uint64) {
	if t.MediaInfo.CodecID != media.CodecDTS || len(t.Frames) == 0 {
		return
	}
	f := &t.Frames[0]
	if f.Offset < windowBase {
		return
	}
	start := f.Offset - windowBase
	if start >= uint64(len(window)) {
		return
	}
	end := start + uint64(f.Size)
	if end > uint64(len(window)) {
		end = uint64(len(window))
	}
	DeriveDTS(t, window[start:end])
}
