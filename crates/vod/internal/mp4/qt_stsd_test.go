// J1 regression: a QuickTime-flavoured audio sample entry (version 1/2, or a
// codec box hidden inside a wave box) must not be copied verbatim into the
// init segment. Chrome's MSE MP4 parser reads the ISO version-0 body and
// treats the QuickTime extension as a child box, so it rejects the whole init
// ("stream parsing failed"); dash.js reports
// CHUNK_DEMUXER_ERROR_APPEND_FAILED. The parser is not the problem:
// parseStsd already understands v1/v2 and unwraps wave, so MediaInfo is
// complete and the synthesised ISO entry (stsd_synth.go) is the correct wire
// form.
//
// The decision rule is deliberately narrow: only the two QuickTime markers
// make an audio entry raw-unusable. Non-AAC ISO entries (dac3/dec3/dOps/dfLa)
// must stay raw, because writeAudioEntry would synthesise an empty codec box
// for them.
package mp4

import (
	"bytes"
	"encoding/binary"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/media"
)

// testBox builds a box: size (BE32), fourcc, payload.
func testBox(typ string, payload []byte) []byte {
	out := make([]byte, 0, 8+len(payload))
	var size [4]byte
	binary.BigEndian.PutUint32(size[:], uint32(8+len(payload)))
	out = append(out, size[:]...)
	out = append(out, typ...)
	return append(out, payload...)
}

// audioStsdBox builds a one-entry stsd box with an mp4a sample entry.
// version selects the QuickTime sound-sample-entry extension (1 adds the
// 16-byte v1 block); wave hides the codec child in a wave box.
func audioStsdBox(version uint16, wave bool, child string) []byte {
	body := make([]byte, 0, 64)
	var v [2]byte
	binary.BigEndian.PutUint16(v[:], version)
	body = append(body, v[:]...)          // version
	body = append(body, 0, 0, 0, 0, 0, 0) // revision + vendor
	body = append(body, 0, 6)             // channels
	body = append(body, 0, 16)            // bits per sample
	body = append(body, 0, 0)             // compression id
	body = append(body, 0, 0)             // packet size
	body = append(body, 0xbb, 0x80, 0, 0) // sample rate 48000<<16
	if version != 0 {
		body = append(body, make([]byte, 16)...) // QuickTime extension
	}
	codec := testBox(child, []byte{0, 0, 0, 0})
	if wave {
		frma := testBox("frma", []byte("mp4a"))
		codec = testBox("wave", append(frma, codec...))
	}
	entryPayload := make([]byte, 0, 16+len(body)+len(codec))
	entryPayload = append(entryPayload, make([]byte, 6)...) // reserved
	entryPayload = append(entryPayload, 0, 1)               // data_reference_index
	entryPayload = append(entryPayload, body...)
	entryPayload = append(entryPayload, codec...)
	entry := testBox("mp4a", entryPayload)
	payload := []byte{0, 0, 0, 0, 0, 0, 0, 1} // version/flags + entry count
	return testBox("stsd", append(payload, entry...))
}

// videoStsdBox builds a v0 avc1 sample entry (ISO layout).
func videoStsdBox() []byte {
	entryPayload := make([]byte, 0, 8+70+12)
	entryPayload = append(entryPayload, make([]byte, 6)...) // reserved
	entryPayload = append(entryPayload, 0, 1)               // data_reference_index
	entryPayload = append(entryPayload, make([]byte, 70)...)
	entryPayload = append(entryPayload, testBox("avcC", []byte{1, 2, 3})...)
	entry := testBox("avc1", entryPayload)
	payload := []byte{0, 0, 0, 0, 0, 0, 0, 1}
	return testBox("stsd", append(payload, entry...))
}

// rawFor wraps an stsd box as the parser's atomInfo and asks rawStsd for the
// bytes the init writer would reuse.
func rawFor(mt media.MediaType, stsd []byte, parseType uint32) []byte {
	a := atomInfo{
		name:    "stsd",
		payload: stsd[8:],
		size:    uint64(len(stsd) - 8),
		start:   0,
		hdrSize: 8,
		walkBuf: stsd,
	}
	tm := &trackMeta{info: media.MediaInfo{MediaType: mt}, trak: trakAtoms{stsd: a}}
	return rawStsd(tm, parseType)
}

func TestRawStsdQuickTimeAudioNotReused(t *testing.T) {
	cases := []struct {
		name string
		mt   media.MediaType
		stsd []byte
		want bool // raw bytes kept?
	}{
		{"iso v0 esds", media.MediaTypeAudio, audioStsdBox(0, false, "esds"), true},
		{"iso v0 ac3 dac3", media.MediaTypeAudio, audioStsdBox(0, false, "dac3"), true},
		{"quicktime v1", media.MediaTypeAudio, audioStsdBox(1, false, "esds"), false},
		{"quicktime v2", media.MediaTypeAudio, audioStsdBox(2, false, "esds"), false},
		{"v0 wave", media.MediaTypeAudio, audioStsdBox(0, true, "esds"), false},
		{"v1 wave", media.MediaTypeAudio, audioStsdBox(1, true, "esds"), false},
		{"video avc1 v0", media.MediaTypeVideo, videoStsdBox(), true},
		{"truncated", media.MediaTypeAudio, []byte{0, 0, 0, 16, 's', 't', 's', 'd', 0, 0, 0, 0, 0, 0, 0, 1}, false},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			got := rawFor(c.mt, c.stsd, media.ParseFlagSaveRawAtoms)
			if c.want && !bytes.Equal(got, c.stsd) {
				t.Fatalf("rawStsd did not keep the raw box (%d bytes)", len(got))
			}
			if !c.want && got != nil {
				t.Fatalf("rawStsd reused %d bytes of a QuickTime/unusable entry", len(got))
			}
		})
	}
	if got := rawFor(media.MediaTypeAudio, audioStsdBox(0, false, "esds"), 0); got != nil {
		t.Fatalf("rawStsd returned bytes without ParseFlagSaveRawAtoms")
	}
}

// TestCorpusAudioInitSampleEntriesISO drives every corpus MP4/MOV through the
// real parse and init writer: the emitted audio sample entry must be the ISO
// version-0 layout with its codec box as a direct child (never a wave box).
func TestCorpusAudioInitSampleEntriesISO(t *testing.T) {
	dir := filepath.Join("..", "..", "tests", "corpus", "files")
	entries, err := os.ReadDir(dir)
	if err != nil {
		t.Skipf("corpus not available: %v", err)
	}
	checked := 0
	for _, ent := range entries {
		name := ent.Name()
		if ent.IsDir() || (!strings.HasSuffix(name, ".mp4") && !strings.HasSuffix(name, ".mov")) {
			continue
		}
		_, tracks := parseTracks(t, name)
		for i := range tracks {
			tr := tracks[i]
			if tr.MediaInfo.MediaType != media.MediaTypeAudio {
				continue
			}
			body, err := BuildInitSegment(InitSegmentParams{
				Tracks:         []media.Track{tr},
				Version:        1,
				DurationMillis: 1000,
				Mode:           InitModeDASH,
			})
			if err != nil {
				t.Fatalf("%s: %v", name, err)
			}
			si := bytes.Index(body, []byte("stsd"))
			if si < 4 {
				t.Fatalf("%s: no stsd", name)
			}
			sentries := parseStsdEntries(t, body[si-4:])
			if len(sentries) != 1 {
				t.Fatalf("%s: %d audio entries, want 1", name, len(sentries))
			}
			e := sentries[0]
			if v := binary.BigEndian.Uint16(e[16:18]); v != 0 {
				t.Errorf("%s: audio sample entry version %d, want ISO version 0", name, v)
			}
			// Sample entry header 8 + sample_entry 8 + 20-byte audio body.
			var children []string
			for off := 36; off+8 <= len(e); {
				size := int(binary.BigEndian.Uint32(e[off:]))
				if size < 8 || off+size > len(e) {
					break
				}
				children = append(children, string(e[off+4:off+8]))
				off += size
			}
			for _, c := range children {
				if c == "wave" {
					t.Errorf("%s: audio entry hides its codec boxes in a wave box", name)
				}
			}
			if tr.MediaInfo.Format == fmtMP4A {
				found := false
				for _, c := range children {
					found = found || c == "esds"
				}
				if !found {
					t.Errorf("%s: AAC audio entry has no direct esds child (%v)", name, children)
				}
			}
			checked++
		}
	}
	if checked == 0 {
		t.Skip("no corpus MP4/MOV audio tracks")
	}
}

// TestBunnyQuickTimeAudioSynthesised pins the one corpus fixture whose source
// entry is QuickTime v1: the parsed track keeps no raw stsd, the video entry
// (avc1 v0) is still copied verbatim, and the built audio init is v0 + esds.
func TestBunnyQuickTimeAudioSynthesised(t *testing.T) {
	_, tracks := parseTracks(t, "bunny_qt.mov")
	var audio, video *media.Track
	for i := range tracks {
		switch tracks[i].MediaInfo.MediaType {
		case media.MediaTypeAudio:
			audio = &tracks[i]
		case media.MediaTypeVideo:
			video = &tracks[i]
		}
	}
	if audio == nil || video == nil {
		t.Fatal("bunny_qt.mov: expected one audio and one video track")
	}
	if audio.RawStsd != nil {
		t.Fatalf("audio RawStsd kept %d bytes of the QuickTime v1 entry", len(audio.RawStsd))
	}
	if video.RawStsd == nil {
		t.Fatal("video RawStsd dropped; the avc1 v0 entry must stay verbatim")
	}
	if audio.MediaInfo.Format != fmtMP4A || len(audio.MediaInfo.ExtraData) == 0 {
		t.Fatalf("parsed audio metadata incomplete: format %08x extra %x",
			audio.MediaInfo.Format, audio.MediaInfo.ExtraData)
	}

	body, err := BuildInitSegment(InitSegmentParams{
		Tracks:         []media.Track{*audio},
		Version:        1,
		DurationMillis: 10069,
		Mode:           InitModeDASH,
	})
	if err != nil {
		t.Fatal(err)
	}
	si := bytes.Index(body, []byte("stsd"))
	e := parseStsdEntries(t, body[si-4:])[0]
	if v := binary.BigEndian.Uint16(e[16:18]); v != 0 {
		t.Fatalf("audio entry version %d, want 0", v)
	}
	if got := string(e[40:44]); got != "esds" {
		t.Fatalf("first child of the audio entry is %q, want esds", got)
	}
	if bytes.Contains(e, []byte("wave")) {
		t.Fatal("synthesised entry still contains a wave box")
	}
	// The synthesis path re-derives the esds from the parsed ExtraData.
	if !bytes.Contains(e, audio.MediaInfo.ExtraData) {
		t.Fatal("synthesised esds does not carry the parsed AudioSpecificConfig")
	}
}
