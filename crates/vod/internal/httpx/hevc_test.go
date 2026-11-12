package httpx

import (
	"bytes"
	"encoding/hex"
	"testing"

	"github.com/kownip/vod/internal/codec"
	"github.com/kownip/vod/internal/media"
)

func TestCompleteHEVCTracks(t *testing.T) {
	extra, _ := hex.DecodeString("01022000000090000000000096f000fcfdfafa17f94f00")
	sample := []byte{0, 0, 0, 3, 64, 1, 11, 0, 0, 0, 3, 66, 1, 22, 0, 0, 0, 3, 68, 1, 33}
	tracks := []media.Track{{MediaInfo: media.MediaInfo{CodecID: media.CodecHEVC, ExtraData: extra}, Frames: []media.Frame{{Offset: 5, Size: uint32(len(sample))}}}}
	e := &Engine{}
	e.completeHEVCTracks(bytes.NewReader(append(make([]byte, 5), sample...)), tracks)
	cfg, err := codec.ParseHVCC(tracks[0].MediaInfo.ExtraData)
	if err != nil {
		t.Fatal(err)
	}
	if len(cfg.Arrays) != 3 {
		t.Fatalf("recovery did not reach track metadata: %x", tracks[0].MediaInfo.ExtraData)
	}
	// Reprocessing a complete configuration must not read the file.
	e.completeHEVCTracks(nil, tracks)
	if len(extra) != 23 || extra[22] != 0 {
		t.Fatal("mutated original configuration")
	}
}
