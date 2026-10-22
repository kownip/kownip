// J1 at the serving seam: the init bodies the engine produces for
// bunny_qt.mov must carry the ISO version-0 audio sample entry with a direct
// esds. The source is a QuickTime sound sample entry (version 1, esds inside
// a wave box); Chrome's MSE rejects that as served ("stream parsing failed" /
// CHUNK_DEMUXER_ERROR_APPEND_FAILED) because it parses the ISO body and then
// reads the QuickTime extension as a child box. The unit decision lives in
// internal/mp4 (rawStsd); this test proves both init flavours (DASH
// single-track and HLS muxed fMP4) use it.
package httpx

import (
	"bytes"
	"context"
	"encoding/binary"
	"testing"

	"github.com/kownip/vod/internal/media"
)

// stsdAudioEntries returns every audio sample entry (fourcc mp4a) found in an
// init segment, as (stsd box, entry) pairs.
func stsdAudioEntries(t *testing.T, init []byte) (entries [][]byte) {
	t.Helper()
	for off := 0; ; {
		i := bytes.Index(init[off:], []byte("stsd"))
		if i < 0 {
			break
		}
		at := off + i - 4 // box start
		stsdSize := int(binary.BigEndian.Uint32(init[at:]))
		if stsdSize < 16 || at+stsdSize > len(init) {
			off = off + i + 4
			continue
		}
		n := int(binary.BigEndian.Uint32(init[at+12:]))
		p := at + 16
		for k := 0; k < n && p+8 <= at+stsdSize; k++ {
			sz := int(binary.BigEndian.Uint32(init[p:]))
			if sz < 8 || p+sz > at+stsdSize {
				break
			}
			if string(init[p+4:p+8]) == "mp4a" {
				entries = append(entries, init[p:p+sz])
			}
			p += sz
		}
		off = at + stsdSize
	}
	return entries
}

func TestEngineInitQuickTimeAudioIsISO(t *testing.T) {
	e, _ := g10Corpus(t)
	asset, err := e.LoadAsset(context.Background(), "bunny_qt.mov")
	if err != nil {
		t.Skipf("bunny_qt.mov not loadable: %v", err)
	}
	cases := []struct {
		mode     InitMode
		route    string
		wantType string
	}{
		{InitModeDASH, "/dash/bunny_qt.mov/init-a1.mp4", "audio/mp4"},
		{InitModeHLS, "/hlsfmp4/bunny_qt.mov/init-v1-a1.mp4", "video/mp4"},
	}
	for _, c := range cases {
		t.Run(c.route, func(t *testing.T) {
			route, err := ParseRoute(c.route)
			if err != nil {
				t.Fatal(err)
			}
			body, contentType, err := e.InitBody(c.mode, route, asset)
			if err != nil {
				t.Fatal(err)
			}
			if contentType != c.wantType {
				t.Errorf("content type %q, want %s", contentType, c.wantType)
			}
			entries := stsdAudioEntries(t, body)
			if len(entries) != 1 {
				t.Fatalf("%d audio sample entries, want 1", len(entries))
			}
			entry := entries[0]
			if v := binary.BigEndian.Uint16(entry[16:18]); v != 0 {
				t.Fatalf("audio entry version %d, want ISO version 0", v)
			}
			// Sample entry header 8 + sample_entry 8 + audio body 20.
			var children []string
			for off := 36; off+8 <= len(entry); {
				sz := int(binary.BigEndian.Uint32(entry[off:]))
				if sz < 8 || off+sz > len(entry) {
					break
				}
				children = append(children, string(entry[off+4:off+8]))
				off += sz
			}
			foundEsds := false
			for _, name := range children {
				if name == "wave" {
					t.Errorf("audio entry still hides its esds in a wave box")
				}
				foundEsds = foundEsds || name == "esds"
			}
			if !foundEsds {
				t.Fatalf("audio entry has no direct esds child (%v)", children)
			}
			var audio media.MediaInfo
			for i := range asset.Tracks {
				if asset.Tracks[i].MediaInfo.MediaType == media.MediaTypeAudio {
					audio = asset.Tracks[i].MediaInfo
				}
			}
			if !bytes.Contains(entry, audio.ExtraData) || len(audio.ExtraData) == 0 {
				t.Fatal("esds does not carry the parsed AudioSpecificConfig")
			}
		})
	}
}
