// Tests for the TS-master wiring: stss presence scan and the key-frame
// bitrate formula (mp4_parser_parse_stsz_atom_key_frame_bitrate,
// vod/mp4/mp4_parser.c:1615). Vectors mirror the C's branches; the
// end-to-end value (154187 on avc_aac.mp4) is pinned by the live master
// comparison, not here.
package httpx

import (
	"testing"

	"github.com/kownip/vod/internal/media"
)

// boxOf builds a minimal MP4 box (32-bit size + type + payload parts).
func boxOf(typ string, parts ...[]byte) []byte {
	n := 8
	for _, p := range parts {
		n += len(p)
	}
	out := []byte{byte(n >> 24), byte(n >> 16), byte(n >> 8), byte(n), typ[0], typ[1], typ[2], typ[3]}
	for _, p := range parts {
		out = append(out, p...)
	}
	return out
}

func stssMoov(withStss bool) []byte {
	var stbl []byte
	if withStss {
		stbl = boxOf("stbl", boxOf("stss", []byte{0, 0, 0, 0, 0, 0, 0, 1}))
	} else {
		stbl = boxOf("stbl")
	}
	moov := boxOf("moov", boxOf("trak", boxOf("mdia", boxOf("minf", stbl))))
	return append(boxOf("ftyp"), moov...)
}

func TestHasStss(t *testing.T) {
	if !hasStss(stssMoov(true)) {
		t.Fatal("hasStss = false with stss present")
	}
	if hasStss(stssMoov(false)) {
		t.Fatal("hasStss = true without stss")
	}
	// Non-MP4 bytes never match (walk rejects the garbage size).
	if hasStss([]byte("....matroska....\x1a\x45\xdf\xa3...........")) {
		t.Fatal("hasStss = true on non-MP4 bytes")
	}
	// Truncated input is safe.
	if hasStss(stssMoov(true)[:10]) {
		t.Fatal("hasStss = true on truncated input")
	}
}

func videoTrack(frames []media.Frame, timescale uint32, full uint64) media.Track {
	return media.Track{
		MediaInfo: media.MediaInfo{
			MediaType:    media.MediaTypeVideo,
			Timescale:    timescale,
			FullDuration: full,
			Video:        &media.VideoInfo{},
		},
		Frames: frames,
	}
}

func mp4Asset(data []byte) *Asset {
	return &Asset{Data: data, Format: media.FormatIDMP4, HasStss: hasStss(data)}
}

func TestVideoKeyFrameBitrateUniform(t *testing.T) {
	// Closed form: uniform_size * keys * timescale * 8 / full_duration.
	frames := []media.Frame{
		{Size: 100, KeyFrame: 1}, {Size: 10}, {Size: 100, KeyFrame: 1}, {Size: 10},
	}
	got := VideoKeyFrameBitrate(mp4Asset(stssMoov(true)),
		videoTrack(frames, 90000, 360000))
	// 100 * 2 * 90000 * 8 / 360000 = 400.
	if got != 400 {
		t.Fatalf("uniform bitrate = %d, want 400", got)
	}
}

func TestVideoKeyFrameBitrateSampled(t *testing.T) {
	// Sampled form over non-uniform sizes.
	frames := []media.Frame{
		{Size: 100, KeyFrame: 1}, {Size: 10}, {Size: 300, KeyFrame: 1}, {Size: 10},
	}
	got := VideoKeyFrameBitrate(mp4Asset(stssMoov(true)),
		videoTrack(frames, 90000, 360000))
	// (100+300) * 2 * 90000 * 8 / (2 * 360000) = 800.
	if got != 800 {
		t.Fatalf("sampled bitrate = %d, want 800", got)
	}
}

func TestVideoKeyFrameBitrateAbsentStss(t *testing.T) {
	// No stss atom: 0 even when every frame is key (D7 all-key). This is the
	// avc_aac_allkey.mp4 case: no I-frame variant on the master.
	frames := []media.Frame{
		{Size: 100, KeyFrame: 1}, {Size: 100, KeyFrame: 1},
	}
	if got := VideoKeyFrameBitrate(mp4Asset(stssMoov(false)), videoTrack(frames, 90000, 360000)); got != 0 {
		t.Fatalf("absent-stss bitrate = %d, want 0", got)
	}
	// Non-MP4 assets (MKV never computes it): 0.
	mkv := &Asset{Data: stssMoov(true), Format: media.FormatIDMKV}
	if got := VideoKeyFrameBitrate(mkv, videoTrack(frames, 90000, 360000)); got != 0 {
		t.Fatalf("mkv bitrate = %d, want 0", got)
	}
}
