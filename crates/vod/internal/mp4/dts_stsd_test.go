package mp4

// Task A3: an audio track with no codec-specific data (DTS-in-Matroska,
// MP3-in-Matroska) must not get an empty DecSpecificInfo descriptor. The
// reference emits `05 00`, which ffmpeg's MP4 header parser rejects with
// "error reading header", so the whole init segment becomes unreadable.

import (
	"bytes"
	"encoding/binary"
	"testing"

	"github.com/kownip/vod/internal/media"
)

func TestSynthAudioEntryWithoutExtraData(t *testing.T) {
	track := media.Track{MediaInfo: media.MediaInfo{
		MediaType: media.MediaTypeAudio,
		CodecID:   media.CodecDTS,
		Format:    fmtMP4A,
		Timescale: 1000,
		Bitrate:   768000,
		Audio:     &media.AudioInfo{Channels: 2, SampleRate: 48000, ObjectTypeID: 0xa9},
	}}
	got, err := BuildInitSegment(InitSegmentParams{
		Tracks:         []media.Track{track},
		Version:        1,
		DurationMillis: 12000,
		Mode:           InitModeHLSFMP4,
	})
	if err != nil {
		t.Fatalf("BuildInitSegment: %v", err)
	}
	si := bytes.Index(got, []byte("stsd"))
	entries := parseStsdEntries(t, got[si-4:])
	if len(entries) != 1 {
		t.Fatalf("entries = %d, want 1", len(entries))
	}
	e := entries[0]
	// entry header(8) + sample_entry(8) + stsd_audio_t(20) + esds(8+27).
	if len(e) != 36+8+27 {
		t.Fatalf("entry size = %d, want %d", len(e), 36+8+27)
	}
	esds := e[36:]
	if string(esds[4:8]) != "esds" {
		t.Fatalf("child box %q, want esds", esds[4:8])
	}
	if size := int(binary.BigEndian.Uint32(esds[:4])); size != len(esds) || size != 35 {
		t.Fatalf("esds size = %d (len %d), want 35", size, len(esds))
	}
	payload := esds[12:] // after size, type and version/flags
	// ES descriptor: tag, len(21), ES_ID(2), flags, DecConfig tag, len(13),
	// object type, stream type, buffer(3), max(4), avg(4), SL(3).
	if payload[0] != 0x03 || payload[1] != 21 {
		t.Fatalf("ES descriptor = % x, want tag 03 len 15", payload[:2])
	}
	if payload[5] != 0x04 || payload[6] != 13 {
		t.Fatalf("DecConfig descriptor = % x, want tag 04 len 0d", payload[5:7])
	}
	if payload[7] != 0xa9 {
		t.Fatalf("object type = 0x%x, want 0xa9", payload[7])
	}
	if payload[20] != 0x06 {
		t.Fatalf("descriptor after DecConfig = 0x%x, want the SL descriptor 0x06 (no empty DecSpecificInfo)", payload[20])
	}
	if !bytes.Equal(payload[20:], []byte{0x06, 0x01, 0x02}) {
		t.Fatalf("SL descriptor = % x", payload[20:])
	}
}
