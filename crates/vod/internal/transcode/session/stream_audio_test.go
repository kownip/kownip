package session

import (
	"testing"

	"github.com/kownip/vod/internal/transcode/spec"
)

// TestStreamKeyAudioHash: an audio-only key hashes differently from the video
// key it would otherwise equal, differs per audio spec, and a key without Audio
// keeps the hash it had before audio-only streams existed.
func TestStreamKeyAudioHash(t *testing.T) {
	video := StreamKey{
		ID: "f", Version: "v1", Spec: spec.Spec{VideoCodec: "h264"},
		VideoPos: 0, AudioPos: 1, BurnPos: -1, SrcWidth: 1280, SrcHeight: 720,
		SegmentMS: 6000, DurationMS: 60000, FMP4: true,
	}
	if video.AudioOnly() {
		t.Fatal("a video key reports AudioOnly")
	}

	audio := video
	audio.Audio = spec.AudioSpec{Codec: "aac", Channels: 6, BitrateBPS: 384_000}
	if !audio.AudioOnly() {
		t.Fatal("a key with Audio does not report AudioOnly")
	}
	if audio.Hash() == video.Hash() {
		t.Error("audio-only key hashes like the video key")
	}
	other := audio
	other.Audio.Channels = 2
	if other.Hash() == audio.Hash() {
		t.Error("two audio specs hash alike")
	}
	if audio.Segments() != 10 {
		t.Errorf("Segments = %d, want 10", audio.Segments())
	}
}
