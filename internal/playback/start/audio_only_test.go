package start

import (
	"encoding/json"
	"net/http"
	"testing"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/vodengine"
)

// eac3File is a 4K HEVC file with E-AC-3 5.1, the case vod's B7 follow-up names.
func eac3File(t *testing.T) catalog.VideoFile {
	t.Helper()
	raw, err := json.Marshal(vodengine.MediaInfo{
		ID: "f1", Container: "matroska",
		Tracks: []vodengine.Track{
			{Index: 0, Number: 1, Type: vodengine.TrackVideo, CodecName: "hevc", Video: &vodengine.VideoInfo{Width: 3840, Height: 2160}},
			{Index: 1, Number: 1, Type: vodengine.TrackAudio, CodecName: "eac3", Default: true, Audio: &vodengine.AudioInfo{Channels: 6}},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	f := probedFile("f1", "", "a.mkv")
	f.MediaInfo = raw
	return f
}

// excludesEAC3 is a Chromium-style profile: HEVC and AAC, no E-AC-3.
const excludesEAC3 = `{"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264", "hevc"], "audio_codecs": ["aac", "opus"]}}`

// audioOnlyEngine advertises the audio-only conversion; the full video
// transcode is refused as it is for an HDR source.
func audioOnlyEngine(audioOnlyServed bool, located *vodengine.Target) fakeEngine {
	engine := engineWithTranscode(func(_ *vodengine.MediaInfo, tg vodengine.Target) (vodengine.Verdict, error) {
		switch {
		case tg.AudioTranscode != nil && audioOnlyServed:
			return vodengine.Verdict{OK: true, Mode: vodengine.ModeTranscode}, nil
		case tg.AudioTranscode != nil:
			return vodengine.Verdict{Tracks: []vodengine.TrackVerdict{{Index: 1, Reason: vodengine.ReasonTranscodeUnavailable}}}, nil
		case tg.Transcode != nil:
			return vodengine.Verdict{Tracks: []vodengine.TrackVerdict{{Index: 0, Reason: vodengine.ReasonHDRUnsupported}}}, nil
		}
		return vodengine.Verdict{OK: true, Mode: vodengine.ModeRemux}, nil
	})
	engine.caps.Transcode.AudioOnly = []string{"aac"}
	engine.locate = func(id string, tg vodengine.Target) (string, error) {
		if located != nil {
			*located = tg
		}
		return "hlsfmp4/" + id + "/master-v1-a1-qaac6r384.m3u8", nil
	}
	return engine
}

func TestStartExcludedEAC3ConvertsAudioOnly(t *testing.T) {
	var located vodengine.Target
	adm := &fakeAdmission{}
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{"m1": {eac3File(t)}}},
		audioOnlyEngine(true, &located), nil, WithAdmission(adm))

	status, raw := post(t, ts, "m1", excludesEAC3)
	if status != http.StatusOK {
		t.Fatalf("status = %d, body = %s", status, raw)
	}
	got := decodeResponse(t, raw)
	if got.Mode != vodengine.ModeTranscode || got.TranscodeReason != "codec_unsupported" {
		t.Errorf("mode = %q reason = %q, want transcode / codec_unsupported", got.Mode, got.TranscodeReason)
	}
	if got.Processing != (trackProcessing{Video: vodengine.ModeRemux, Audio: vodengine.ModeTranscode}) {
		t.Errorf("processing = %+v, want remuxed video and transcoded audio", got.Processing)
	}
	want := vodengine.AudioTranscodeSpec{Codec: "aac", Channels: 6, BitrateBPS: 384_000}
	if located.AudioTranscode == nil || *located.AudioTranscode != want || located.Transcode != nil {
		t.Errorf("located target = %+v, want audio-only %+v and no video transcode", located, want)
	}
	if adm.calls != 0 {
		t.Errorf("admission asked %d times; an audio-only conversion is not a video transcode", adm.calls)
	}
}

// With the conversion refused and the full transcode refused, the start is a
// 422 cannot_play. It never answers with the E-AC-3 remux the client excluded.
func TestStartExcludedEAC3RefusedIsCannotPlay(t *testing.T) {
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{"m1": {eac3File(t)}}},
		audioOnlyEngine(false, nil), nil)

	status, raw := post(t, ts, "m1", excludesEAC3)
	if status != http.StatusUnprocessableEntity {
		t.Fatalf("status = %d, body = %s; want 422", status, raw)
	}
	if code := decodeError(t, raw).Error.Code; code != "cannot_play" {
		t.Errorf("code = %q, want cannot_play", code)
	}

	// A client that lists E-AC-3 still gets the remux.
	status, raw = post(t, ts, "m1", `{"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["hevc"], "audio_codecs": ["aac", "eac3"]}}`)
	if status != http.StatusOK {
		t.Fatalf("E-AC-3 client: status = %d, body = %s", status, raw)
	}
	if got := decodeResponse(t, raw); got.Mode != vodengine.ModeRemux {
		t.Errorf("E-AC-3 client mode = %q, want remux", got.Mode)
	}
}

// A video the client excluded is refused, not remuxed, and the 422 says which
// codec the client cannot play.
func TestStartExcludedVideoRefusedIsCannotPlay(t *testing.T) {
	ts := newServer(t, fakeItems{files: map[string][]catalog.VideoFile{"m1": {eac3File(t)}}},
		audioOnlyEngine(true, nil), nil)

	status, raw := post(t, ts, "m1", `{"profile": {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac", "eac3"]}}`)
	if status != http.StatusUnprocessableEntity {
		t.Fatalf("status = %d, body = %s; want 422", status, raw)
	}
	e := decodeError(t, raw).Error
	if e.Code != "cannot_play" {
		t.Errorf("code = %q, want cannot_play", e.Code)
	}
	want := "This file's video hevc codec isn't supported by this client, and the server couldn't convert it."
	if e.Message != want {
		t.Errorf("message = %q, want %q", e.Message, want)
	}
}
