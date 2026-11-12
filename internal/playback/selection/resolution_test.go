package selection

import (
	"errors"
	"strings"
	"testing"

	"github.com/kownip/moss/internal/vodengine"
)

func sizedInfo(width, height int) *vodengine.MediaInfo {
	v := track(0, 1, vodengine.TrackVideo, "h264", "und")
	v.Video = &vodengine.VideoInfo{Width: width, Height: height}
	return testInfo(v, track(1, 1, vodengine.TrackAudio, "aac", "eng"))
}

func limited(maxWidth, maxHeight int) ClientProfile {
	p := testProfile()
	p.MaxWidth, p.MaxHeight = maxWidth, maxHeight
	return p
}

// A stream larger than the client's limit is not a remux the client plays, so
// the engine is asked for a downscaled transcode, sized to fit both limits.
func TestSelectTranscodesWhenLargerThanProfile(t *testing.T) {
	cases := []struct {
		name          string
		width, height int
		maxW, maxH    int
		wantMode      vodengine.Mode
		wantHeight    int
	}{
		{"4K to a 1080p client", 3840, 2160, 1920, 1080, vodengine.ModeTranscode, 1080},
		{"height limit only", 3840, 2160, 0, 1080, vodengine.ModeTranscode, 1080},
		{"width limit only, scope picture", 4096, 1716, 1920, 0, vodengine.ModeTranscode, 804},
		{"both limits, width is the tighter", 3840, 2160, 1280, 1080, vodengine.ModeTranscode, 720},
		{"exactly the limit stays a remux", 1920, 1080, 1920, 1080, vodengine.ModeRemux, 0},
		{"no limit stays a remux", 3840, 2160, 0, 0, vodengine.ModeRemux, 0},
		{"unknown size stays a remux", 0, 0, 1920, 1080, vodengine.ModeRemux, 0},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			info := sizedInfo(c.width, c.height)
			if c.width == 0 {
				info.Tracks[0].Video = nil
			}
			sel, err := Select(info, transcodeCaps(), limited(c.maxW, c.maxH), Preferences{}, QualityOriginal, 0, remuxOrTranscode)
			if err != nil {
				t.Fatal(err)
			}
			if sel.Mode != c.wantMode {
				t.Fatalf("mode = %q, want %q", sel.Mode, c.wantMode)
			}
			if c.wantMode == vodengine.ModeRemux {
				return
			}
			if sel.TranscodeReason != TranscodeReasonResolution {
				t.Errorf("reason = %q, want %q", sel.TranscodeReason, TranscodeReasonResolution)
			}
			if sel.Target.Transcode == nil || sel.Target.Transcode.MaxHeight != c.wantHeight {
				t.Errorf("transcode = %+v, want max height %d", sel.Target.Transcode, c.wantHeight)
			}
		})
	}
}

// With no transcode to offer, an oversize video is refused with its size and the
// client's limit in the message, not remuxed for a client that cannot take it.
func TestSelectRefusesOversizeWithoutTranscode(t *testing.T) {
	_, err := Select(sizedInfo(3840, 2160), testCaps(), limited(1920, 1080), Preferences{}, QualityOriginal, 0, playable)
	var cp *CannotPlayError
	if !errors.As(err, &cp) {
		t.Fatalf("err = %v, want *CannotPlayError", err)
	}
	for _, want := range []string{"3840x2160", "1920x1080", "transcoding is turned off"} {
		if !strings.Contains(cp.Message, want) {
			t.Errorf("message %q lacks %q", cp.Message, want)
		}
	}
	if strings.Contains(cp.Message, "codec") {
		t.Errorf("message %q blames the codec", cp.Message)
	}
}

// A file with an unsupported codec and an oversize picture reports the codec.
func TestSelectResolutionReasonYieldsToCodec(t *testing.T) {
	info := sizedInfo(3840, 2160)
	info.Tracks[0].CodecName = "hevc"
	p := limited(1920, 1080)
	p.VideoCodecs = []string{"h264"}
	sel, err := Select(info, transcodeCaps(), p, Preferences{}, QualityOriginal, 0, remuxOrTranscode)
	if err != nil {
		t.Fatal(err)
	}
	if sel.TranscodeReason != TranscodeReasonCodecUnsupported {
		t.Errorf("reason = %q, want %q", sel.TranscodeReason, TranscodeReasonCodecUnsupported)
	}
}
