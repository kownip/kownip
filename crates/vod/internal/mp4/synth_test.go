// Synthesised-stsd tests: the no-RawStsd path (non-MP4 sources, or MP4
// without PARSE_FLAG_SAVE_RAW_ATOMS). The reference always reuses raw stsd
// for MP4 (byte-identity is proven by TestInitSegmentsByteIdentical), so
// these assertions are structural: analytic sizes, entry layout, codec
// boxes, and an esds round-trip through codec.ParseESDS.
package mp4

import (
	"bytes"
	"encoding/binary"
	"testing"

	"github.com/kownip/vod/internal/codec"
	"github.com/kownip/vod/internal/media"
)

func synthTracks(t *testing.T, fixture string) []media.Track {
	t.Helper()
	_, tracks := parseTracks(t, fixture)
	out := rescaledAll(tracks)
	for i := range out {
		out[i].RawStsd = nil // force synthesis
	}
	return out
}

// parseStsdEntries splits a built stsd box into its sample entries.
func parseStsdEntries(t *testing.T, stsd []byte) [][]byte {
	t.Helper()
	if string(stsd[4:8]) != "stsd" {
		t.Fatalf("not an stsd box: %q", stsd[4:8])
	}
	n := binary.BigEndian.Uint32(stsd[12:16])
	var out [][]byte
	p := 16
	for i := uint32(0); i < n; i++ {
		sz := int(binary.BigEndian.Uint32(stsd[p:]))
		out = append(out, stsd[p:p+sz])
		p += sz
	}
	return out
}

func TestSynthVideoStsd(t *testing.T) {
	for _, fx := range []string{"avc_aac.mp4", "hevc_aac.mp4"} {
		tracks := synthTracks(t, fx)
		var video media.Track
		for _, tr := range tracks {
			if tr.MediaInfo.MediaType == media.MediaTypeVideo {
				video = tr
			}
		}
		got, err := BuildInitSegment(InitSegmentParams{
			Tracks:         []media.Track{video},
			Version:        1,
			DurationMillis: 12000,
			Mode:           InitModeDASH,
		})
		if err != nil {
			t.Fatalf("%s: %v", fx, err)
		}
		si := bytes.Index(got, []byte("stsd"))
		entries := parseStsdEntries(t, got[si-4:])
		if len(entries) != 1 {
			t.Fatalf("%s: %d entries, want 1", fx, len(entries))
		}
		e := entries[0]
		// Entry layout: size + format + sample_entry(8) + video body(70).
		body := e[8+8 : 8+8+70]
		if w := binary.BigEndian.Uint16(body[16:18]); w != 640 {
			t.Fatalf("%s: width %d", fx, w)
		}
		if h := binary.BigEndian.Uint16(body[18:20]); h != 360 {
			t.Fatalf("%s: height %d", fx, h)
		}
		// Codec box verbatim after the 70-byte body.
		rest := e[8+8+70:]
		wantBox := "avcC"
		if video.MediaInfo.CodecID == media.CodecHEVC {
			wantBox = "hvcC"
		}
		if string(rest[4:8]) != wantBox {
			t.Fatalf("%s: codec box %q, want %s", fx, rest[4:8], wantBox)
		}
		if !bytes.Equal(rest[8:], video.MediaInfo.ExtraData) {
			t.Fatalf("%s: codec box payload != extra_data", fx)
		}
		if len(e) != int(8+8+70+8+len(video.MediaInfo.ExtraData)) {
			t.Fatalf("%s: entry size %d mismatch", fx, len(e))
		}
	}
}

func TestSynthAudioStsdEsdsRoundTrip(t *testing.T) {
	tracks := synthTracks(t, "avc_aac.mp4")
	var audio media.Track
	for _, tr := range tracks {
		if tr.MediaInfo.MediaType == media.MediaTypeAudio {
			audio = tr
		}
	}
	got, err := BuildInitSegment(InitSegmentParams{
		Tracks:         []media.Track{audio},
		Version:        2,
		DurationMillis: 12021,
		Mode:           InitModeDASH,
	})
	if err != nil {
		t.Fatal(err)
	}
	si := bytes.Index(got, []byte("stsd"))
	entries := parseStsdEntries(t, got[si-4:])
	e := entries[0]
	// Entry layout: size + format + sample_entry(8) + audio body(20).
	body := e[8+8 : 8+8+20]
	if ch := binary.BigEndian.Uint16(body[8:10]); ch != 2 {
		t.Fatalf("channels %d", ch)
	}
	if b := binary.BigEndian.Uint16(body[10:12]); b != 16 {
		t.Fatalf("bits %d", b)
	}
	if r := binary.BigEndian.Uint16(body[16:18]); r != 48000 {
		t.Fatalf("sample rate %d", r)
	}
	rest := e[8+8+20:]
	if string(rest[4:8]) != "esds" {
		t.Fatalf("box %q, want esds", rest[4:8])
	}
	if got, want := int(binary.BigEndian.Uint32(rest[:4])), 8+29+len(audio.MediaInfo.ExtraData); got != want {
		t.Fatalf("esds size %d, want %d", got, want)
	}
	// The esds must parse back to the same AudioSpecificConfig + object type.
	ot, asc, _, err := codec.ParseESDS(rest[8:])
	if err != nil {
		t.Fatalf("ParseESDS: %v", err)
	}
	if ot != audio.MediaInfo.Audio.ObjectTypeID {
		t.Fatalf("object type %d, want %d", ot, audio.MediaInfo.Audio.ObjectTypeID)
	}
	if !bytes.Equal(asc, audio.MediaInfo.ExtraData) {
		t.Fatal("esds ASC round-trip mismatch")
	}
}

func TestBuildInitSegmentErrors(t *testing.T) {
	if _, err := BuildInitSegment(InitSegmentParams{}); err == nil {
		t.Fatal("empty tracks: want error")
	}
	sub := media.Track{}
	sub.MediaInfo.MediaType = media.MediaTypeSubtitle
	if _, err := BuildInitSegment(InitSegmentParams{Tracks: []media.Track{sub}}); err == nil {
		t.Fatal("subtitle: want error")
	}
}
