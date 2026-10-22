package mkv

// Tests for task A3: ffmpeg's Matroska muxer writes no CodecPrivate for A_DTS,
// which used to fail the whole parse. The track must now parse, carry the
// audio parameters the MP4 sample entry needs, and derive what the container
// does not declare from the first DTS core frame.

import (
	"os"
	"os/exec"
	"path/filepath"
	"testing"

	"github.com/kownip/vod/internal/media"
)

func dtsRawTrack() rawTrack {
	return rawTrack{
		num:        2,
		typ:        TrackTypeAudio,
		codecID:    []byte("A_DTS"),
		sampleRate: 48000,
		channels:   2,
	}
}

// TestBuildTracksDTSWithoutCodecPrivate is the core regression: A_DTS must not
// be rejected for a missing CodecPrivate, and it must be presented exactly the
// way the MP4 writer consumes a DTS-in-MP4 source (mp4a sample entry + esds
// object type 0xA9, no DecSpecificInfo). That is what ffmpeg itself writes.
func TestBuildTracksDTSWithoutCodecPrivate(t *testing.T) {
	tracks, err := buildTracks([]rawTrack{dtsRawTrack()}, 1000, 12000,
		media.ParseParams{CodecsMask: ^uint64(0)}, sourceTags{})
	if err != nil {
		t.Fatalf("buildTracks: %v", err)
	}
	if len(tracks) != 1 {
		t.Fatalf("tracks = %d, want 1", len(tracks))
	}
	info := tracks[0].MediaInfo
	if info.CodecID != media.CodecDTS {
		t.Errorf("codec = %d, want DTS", info.CodecID)
	}
	if info.Format != FormatMP4A {
		t.Errorf("format = 0x%x, want FormatMP4A (0x%x)", info.Format, uint32(FormatMP4A))
	}
	if info.Audio == nil {
		t.Fatal("audio info is nil")
	}
	if info.Audio.ObjectTypeID != 0xa9 {
		t.Errorf("object type = 0x%x, want 0xa9", info.Audio.ObjectTypeID)
	}
	if len(info.ExtraData) != 0 {
		t.Errorf("extra data = %x, want none", info.ExtraData)
	}
	if info.Audio.SampleRate != 48000 || info.Audio.Channels != 2 {
		t.Errorf("declared %d Hz %d ch, want 48000/2", info.Audio.SampleRate, info.Audio.Channels)
	}
}

// TestBuildTracksDropsAudioWithoutExtraData pins the fallback for the other
// CodecPrivate-requiring audio codecs: the track is dropped, the file is not
// failed. Video keeps the old whole-file failure because H.264/HEVC cannot be
// described without their codec private data.
func TestBuildTracksDropsAudioWithoutExtraData(t *testing.T) {
	for _, codecID := range []string{"A_AAC", "A_VORBIS", "A_OPUS", "A_FLAC"} {
		t.Run(codecID, func(t *testing.T) {
			raw := []rawTrack{{
				num:     1,
				typ:     TrackTypeAudio,
				codecID: []byte(codecID),
			}}
			tracks, err := buildTracks(raw, 1000, 12000,
				media.ParseParams{CodecsMask: ^uint64(0)}, sourceTags{})
			if err != nil {
				t.Fatalf("buildTracks: %v (want the track dropped, not the file failed)", err)
			}
			if len(tracks) != 0 {
				t.Fatalf("tracks = %d, want 0 (dropped)", len(tracks))
			}
		})
	}

	video := rawTrack{
		num:        1,
		typ:        TrackTypeVideo,
		codecID:    []byte("V_MPEG4/ISO/AVC"),
		pixelWidth: 640, pixelHeight: 360,
		defaultDuration: 33333333,
	}
	if _, err := buildTracks([]rawTrack{video}, 1000, 12000,
		media.ParseParams{CodecsMask: ^uint64(0)}, sourceTags{}); err == nil {
		t.Fatal("buildTracks accepted video without CodecPrivate, want the existing failure")
	}
}

// TestDeriveDTSFromFirstFrame pins the derivation path: when the Matroska
// Audio element did not declare the rate/channels (or the file declares none),
// the first core frame supplies them plus the bit rate.
func TestDeriveDTSFromFirstFrame(t *testing.T) {
	frame := dtsTestCoreFrame(13, 15, 2, 16, 1024)
	track := media.Track{
		MediaInfo: media.MediaInfo{
			CodecID:   media.CodecDTS,
			MediaType: media.MediaTypeAudio,
			Audio:     &media.AudioInfo{},
		},
		Frames: []media.Frame{{Offset: 100, Size: uint32(len(frame))}},
	}
	window := make([]byte, 512)
	copy(window[100:], frame)

	deriveDTS(&track, window, 0)

	if got := track.MediaInfo.Audio.SampleRate; got != 48000 {
		t.Errorf("sample rate = %d, want 48000", got)
	}
	if got := track.MediaInfo.Audio.Channels; got != 2 {
		t.Errorf("channels = %d, want 2", got)
	}
	if got := track.MediaInfo.Bitrate; got != 768000 {
		t.Errorf("bit rate = %d, want 768000", got)
	}

	// The container's own values win: Matroska is authoritative.
	declared := media.Track{
		MediaInfo: media.MediaInfo{
			CodecID:   media.CodecDTS,
			MediaType: media.MediaTypeAudio,
			Bitrate:   640000,
			Audio:     &media.AudioInfo{SampleRate: 44100, Channels: 1},
		},
		Frames: []media.Frame{{Offset: 100, Size: uint32(len(frame))}},
	}
	deriveDTS(&declared, window, 0)
	if got := declared.MediaInfo.Audio.SampleRate; got != 44100 {
		t.Errorf("declared sample rate overwritten: %d", got)
	}
	if got := declared.MediaInfo.Audio.Channels; got != 1 {
		t.Errorf("declared channels overwritten: %d", got)
	}
	if got := declared.MediaInfo.Bitrate; got != 640000 {
		t.Errorf("declared bit rate overwritten: %d", got)
	}

	// A frame that is not a DTS core frame leaves everything untouched.
	bad := media.Track{
		MediaInfo: media.MediaInfo{
			CodecID:   media.CodecDTS,
			MediaType: media.MediaTypeAudio,
			Audio:     &media.AudioInfo{SampleRate: 32000, Channels: 1},
		},
		Frames: []media.Frame{{Offset: 100, Size: 10}},
	}
	deriveDTS(&bad, make([]byte, 512), 0)
	if bad.MediaInfo.Audio.SampleRate != 32000 || bad.MediaInfo.Audio.Channels != 1 {
		t.Errorf("bad frame changed the track: %+v", bad.MediaInfo.Audio)
	}
}

// dtsTestCoreFrame builds a core frame header (see the codec package test for
// the field order) followed by zero payload.
func dtsTestCoreFrame(sfreq, rate, amode, nblks, frameSize uint32) []byte {
	out := make([]byte, frameSize)
	out[0], out[1], out[2], out[3] = 0x7f, 0xfe, 0x80, 0x01
	bits := []struct {
		v uint32
		n int
	}{
		{0, 1}, {31, 5}, {0, 1}, {nblks - 1, 7}, {frameSize - 1, 14},
		{amode, 6}, {sfreq, 4}, {rate, 5},
	}
	pos := 32
	for _, f := range bits {
		for i := f.n - 1; i >= 0; i-- {
			if f.v&(1<<uint(i)) != 0 {
				out[pos/8] |= 1 << uint(7-pos%8)
			}
			pos++
		}
	}
	return out
}

// TestDTSMKVFromFFmpeg is the end-to-end reader regression on a real muxer
// output: a 12 s H.264 + DTS Matroska. The DTS track must parse, keep the
// stream parameters ffprobe reports, and carry a usable frame table.
func TestDTSMKVFromFFmpeg(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	src := filepath.Join("..", "..", "tests", "corpus", "files", "avc_aac.mkv")
	if _, err := os.Stat(src); err != nil {
		t.Skipf("corpus file missing: %v", err)
	}
	out := filepath.Join(t.TempDir(), "dts_av.mkv")
	cmd := exec.Command(ffmpeg, "-hide_banner", "-v", "error",
		"-i", src,
		"-f", "lavfi", "-i", "sine=frequency=440:duration=12:sample_rate=48000",
		"-map", "0:v:0", "-map", "1:a:0",
		"-c:v", "copy", "-c:a", "dca", "-strict", "-2", "-b:a", "768k", "-ac", "2",
		"-shortest", out, "-y")
	if msg, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("ffmpeg: %v: %s", err, msg)
	}
	data, err := os.ReadFile(out)
	if err != nil {
		t.Fatal(err)
	}

	tracks, md, err := ParseAll(data, fullParams())
	if err != nil {
		t.Fatalf("ParseAll: %v", err)
	}
	var dts *media.Track
	for i := range tracks {
		if tracks[i].MediaInfo.CodecID == media.CodecDTS {
			dts = &tracks[i]
		}
	}
	if dts == nil {
		t.Fatalf("DTS track missing; tracks: %+v", tracks)
	}
	if md == nil {
		t.Fatal("nil base metadata")
	}
	dur, _ := md.DurationAndTimescale()
	if dur == 0 {
		t.Error("duration is zero")
	}
	info := dts.MediaInfo
	if info.Format != FormatMP4A {
		t.Errorf("format = 0x%x, want FormatMP4A", info.Format)
	}
	if info.Audio == nil {
		t.Fatal("audio info is nil")
	}
	if info.Audio.SampleRate != 48000 {
		t.Errorf("sample rate = %d, want 48000", info.Audio.SampleRate)
	}
	if info.Audio.Channels != 2 {
		t.Errorf("channels = %d, want 2", info.Audio.Channels)
	}
	if info.Audio.ObjectTypeID != 0xa9 {
		t.Errorf("object type = 0x%x, want 0xa9", info.Audio.ObjectTypeID)
	}
	if info.Bitrate != 768000 {
		t.Errorf("bit rate = %d, want 768000 (from the first core frame)", info.Bitrate)
	}
	if len(dts.Frames) == 0 {
		t.Fatal("no frames")
	}
	var total uint64
	for _, f := range dts.Frames {
		total += uint64(f.Duration)
	}
	if total < 11500 || total > 12500 {
		t.Errorf("frame durations total %d ms, want about 12000", total)
	}
	if dts.Frames[0].Size != 1024 {
		t.Errorf("first frame size = %d, want 1024", dts.Frames[0].Size)
	}
}
