package mkv

import (
	"bytes"
	"encoding/binary"
	"encoding/hex"
	"testing"

	"github.com/kownip/vod/internal/codec"
	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/mp4"
)

func TestCompleteHEVCConfig(t *testing.T) {
	// Alice in Borderland's Matroska CodecPrivate has no parameter-set arrays.
	extra, _ := hex.DecodeString("01022000000090000000000096f000fcfdfafa17f94f00")
	original := append([]byte(nil), extra...)
	for _, width := range []int{1, 2, 3, 4} {
		t.Run(string(rune('0'+width)), func(t *testing.T) {
			header := append([]byte(nil), extra...)
			header[21] = header[21]&0xfc | byte(width-1)
			var sample []byte
			units := [][]byte{{64, 1, 11}, {66, 1, 22}, {68, 1, 33}, {38, 1, 44}}
			for _, unit := range units {
				var size [4]byte
				binary.BigEndian.PutUint32(size[:], uint32(len(unit)))
				sample = append(sample, size[4-width:]...)
				sample = append(sample, unit...)
			}
			repaired, err := CompleteHEVCConfig(header, sample)
			if err != nil {
				t.Fatal(err)
			}
			cfg, err := codec.ParseHVCC(repaired)
			if err != nil {
				t.Fatal(err)
			}
			for i, unit := range units[:3] {
				got := cfg.Arrays[byte(32+i)]
				if len(got) != 1 || !bytes.Equal(got[0], unit) {
					t.Fatalf("parameter set %d = %x", i, got)
				}
			}
			// The actual init writer must carry the recovered config, not the empty
			// CodecPrivate record that Safari previously received.
			init, err := mp4.BuildInitSegment(mp4.InitSegmentParams{Tracks: []media.Track{{MediaInfo: media.MediaInfo{
				MediaType: media.MediaTypeVideo, CodecID: media.CodecHEVC, Format: FormatHVC1,
				Timescale: 1000, ExtraData: repaired, Video: &media.VideoInfo{Width: 3840, Height: 2160},
			}}}, DurationMillis: 1000})
			if err != nil {
				t.Fatal(err)
			}
			if !bytes.Contains(init, append([]byte("hvcC"), repaired...)) {
				t.Fatal("init missing repaired hvcC")
			}
			unchanged, err := CompleteHEVCConfig(repaired, nil)
			if err != nil || !bytes.Equal(unchanged, repaired) {
				t.Fatal("complete config changed")
			}
			for _, bad := range [][]byte{nil, sample[:len(sample)-1], sample[:width+3]} {
				if _, err := CompleteHEVCConfig(header, bad); err == nil {
					t.Fatal("accepted missing or truncated parameter sets")
				}
			}
		})
	}
	if !bytes.Equal(extra, original) {
		t.Fatal("mutated input config")
	}
	if _, err := CompleteHEVCConfig([]byte{1}, nil); err == nil {
		t.Fatal("accepted invalid hvcC")
	}
}
