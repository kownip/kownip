package webm

import (
	"bytes"
	"math"
	"testing"

	"github.com/kownip/vod/internal/ebml"
	"github.com/kownip/vod/internal/media"
)

// opusTestMediaInfo builds the MKV-source Opus track shape: the reader
// carries the C's 11-byte dOps synth as ExtraData (undecodable as
// CodecPrivate), with honest channels/rate/delay fields.
func opusTestMediaInfo() *media.MediaInfo {
	return &media.MediaInfo{
		MediaType:  media.MediaTypeAudio,
		CodecID:    media.CodecOpus,
		Timescale:  90000,
		CodecDelay: 6500000,
		ExtraData:  []byte{0x00, 0x02, 0x01, 0x38, 0x00, 0x00, 0xbb, 0x80, 0x00, 0x00, 0x00},
		Audio:      &media.AudioInfo{Channels: 1, SampleRate: 48000},
	}
}

func vp9TestTrack() media.Track {
	return media.Track{
		MediaInfo: media.MediaInfo{
			MediaType:      media.MediaTypeVideo,
			CodecID:        media.CodecVP9,
			Timescale:      90000,
			DurationMillis: 12000,
			Video:          &media.VideoInfo{Width: 640, Height: 360},
		},
	}
}

// walkInit re-parses an init segment with the project's EBML reader
// (internal/ebml) into a tree of (id, payload) pairs. It is the
// independent second opinion on the writer: shared-reader bugs would hide
// in a writer-side re-parse, but internal/ebml is the demuxer's reader,
// ported from ebml.c, not from the builder.
func walkInit(t *testing.T, buf []byte) (segPayload []byte) {
	t.Helper()
	c := &ebml.Cursor{Buf: buf, Pos: 0, End: len(buf)}
	hdr, err := c.ParseHeader()
	if err != nil {
		t.Fatalf("ParseHeader: %v", err)
	}
	if string(hdr.DocType) != "webm" {
		t.Fatalf("DocType = %q, want webm", hdr.DocType)
	}
	id, _, err := c.ReadID()
	if err != nil || id != idSegment {
		t.Fatalf("second element = %x, %v; want Segment", id, err)
	}
	size, err := c.ReadSize(false)
	if err != nil {
		t.Fatalf("Segment size: %v", err)
	}
	start := c.Pos
	end := start + int(size)
	if end != len(buf) {
		t.Fatalf("Segment payload [%d,%d), body is %d bytes", start, end, len(buf))
	}
	return buf[start:end]
}

// collectChildren splits one master payload into (id, payload) pairs.
func collectChildren(t *testing.T, payload []byte) []struct {
	id      uint32
	payload []byte
} {
	t.Helper()
	var out []struct {
		id      uint32
		payload []byte
	}
	c := &ebml.Cursor{Buf: payload, Pos: 0, End: len(payload)}
	for c.Pos < c.End {
		id, _, err := c.ReadID()
		if err != nil {
			t.Fatalf("child id: %v", err)
		}
		// Peek the size vint manually: read + advance via a sub-cursor.
		sub := &ebml.Cursor{Buf: payload, Pos: c.Pos, End: c.End}
		size, err := sub.ReadSize(false)
		if err != nil {
			t.Fatalf("child size: %v", err)
		}
		start := sub.Pos
		end := start + int(size)
		out = append(out, struct {
			id      uint32
			payload []byte
		}{id, payload[start:end]})
		c.Pos = end
	}
	return out
}

func findChild(children []struct {
	id      uint32
	payload []byte
}, id uint32) []byte {
	for _, c := range children {
		if c.id == id {
			return c.payload
		}
	}
	return nil
}

func TestInitSegmentRoundTripVideo(t *testing.T) {
	body, err := BuildInitSegment(InitParams{Track: vp9TestTrack(), TrackUID: 12345})
	if err != nil {
		t.Fatalf("BuildInitSegment: %v", err)
	}
	// Fixed prefix: static header + Segment ID + unknown size.
	if !bytes.Equal(body[:len(webmHeader)], webmHeader) {
		t.Error("init does not open with the static webm header")
	}
	off := len(webmHeader)
	if !(body[off] == 0x18 && body[off+1] == 0x53 && body[off+2] == 0x80 && body[off+3] == 0x67) {
		t.Errorf("no Segment ID at %d: %x", off, body[off:off+4])
	}
	if !bytes.Equal(body[off+4:off+12], unknownSize8) {
		t.Errorf("Segment size = %x, want unknown-size marker", body[off+4:off+12])
	}

	seg := walkInit(t, body)
	top := collectChildren(t, seg)
	if len(top) != 2 || top[0].id != idInfo || top[1].id != idTracks {
		t.Fatalf("Segment children = %x, want [Info Tracks]", childIDs(top))
	}

	info := collectChildren(t, top[0].payload)
	if got := uval(t, findChild(info, idTimecodeScale)); got != 1000000 {
		t.Errorf("TimecodeScale = %d, want 1000000", got)
	}
	if got := fval(t, findChild(info, idDuration)); got != 12000.0 {
		t.Errorf("Duration = %v, want 12000", got)
	}

	tracks := collectChildren(t, top[1].payload)
	if len(tracks) != 1 || tracks[0].id != idTrackEntry {
		t.Fatalf("Tracks children = %x, want one TrackEntry", childIDs(top))
	}
	entry := collectChildren(t, tracks[0].payload)
	if got := uval(t, findChild(entry, idTrackNumber)); got != 1 {
		t.Errorf("TrackNumber = %d, want 1", got)
	}
	if got := uval(t, findChild(entry, idTrackUID)); got != 12345 {
		t.Errorf("TrackUID = %d, want 12345", got)
	}
	if got := string(findChild(entry, idTrackCodecID)); got != "V_VP9" {
		t.Errorf("CodecID = %q, want V_VP9", got)
	}
	if got := uval(t, findChild(entry, idTrackType)); got != 1 {
		t.Errorf("TrackType = %d, want 1 (video)", got)
	}
	if findChild(entry, idCodecPrivate) != nil {
		t.Error("video TrackEntry carries CodecPrivate (D-W3: must be absent)")
	}
	if findChild(entry, idCodecDelay) != nil {
		t.Error("video TrackEntry carries CodecDelay with delay 0")
	}
	video := collectChildren(t, findChild(entry, idTrackVideo))
	if got := uval(t, findChild(video, idPixelWidth)); got != 640 {
		t.Errorf("PixelWidth = %d, want 640", got)
	}
	if got := uval(t, findChild(video, idPixelHeight)); got != 360 {
		t.Errorf("PixelHeight = %d, want 360", got)
	}
}

func TestInitSegmentRoundTripAudio(t *testing.T) {
	track := media.Track{MediaInfo: *opusTestMediaInfo()}
	track.MediaInfo.DurationMillis = 12007
	body, err := BuildInitSegment(InitParams{Track: track, TrackUID: 999})
	if err != nil {
		t.Fatalf("BuildInitSegment: %v", err)
	}
	seg := walkInit(t, body)
	top := collectChildren(t, seg)
	entry := collectChildren(t, findChild(top, idTracks))
	if len(entry) != 1 || entry[0].id != idTrackEntry {
		t.Fatalf("Tracks children = %x", childIDs(entry))
	}
	fields := collectChildren(t, entry[0].payload)
	if got := string(findChild(fields, idTrackCodecID)); got != "A_OPUS" {
		t.Errorf("CodecID = %q, want A_OPUS", got)
	}
	if got := uval(t, findChild(fields, idTrackType)); got != 2 {
		t.Errorf("TrackType = %d, want 2 (audio)", got)
	}
	if got := uval(t, findChild(fields, idCodecDelay)); got != 6500000 {
		t.Errorf("CodecDelay = %d, want 6500000", got)
	}
	priv := findChild(fields, idCodecPrivate)
	if len(priv) != 19 || string(priv[:8]) != "OpusHead" {
		t.Errorf("CodecPrivate = %x, want 19-byte OpusHead", priv)
	}
	audio := collectChildren(t, findChild(fields, idTrackAudio))
	if got := fval(t, findChild(audio, idSamplingFreq)); got != 48000.0 {
		t.Errorf("SamplingFrequency = %v, want 48000", got)
	}
	if got := uval(t, findChild(audio, idChannels)); got != 1 {
		t.Errorf("Channels = %d, want 1", got)
	}
	if findChild(audio, idBitDepth) != nil {
		t.Error("BitDepth present with bits_per_sample 0 (C omits it)")
	}
}

// Masters keep the C's fixed 8-byte size form (only the Segment is
// unknown-size): every master size prefix must be 0x01 + 7 bytes.
func TestMastersUse8ByteSizes(t *testing.T) {
	body, err := BuildInitSegment(InitParams{Track: vp9TestTrack(), TrackUID: 7})
	if err != nil {
		t.Fatalf("BuildInitSegment: %v", err)
	}
	// Info master: Segment payload opens with 0x1549A966 then 01 + 7 bytes.
	segStart := len(webmHeader) + 4 + 8
	if !bytes.Equal(body[segStart:segStart+4], []byte{0x15, 0x49, 0xa9, 0x66}) {
		t.Fatalf("no Info at Segment start: %x", body[segStart:segStart+4])
	}
	if body[segStart+4] != 0x01 {
		t.Errorf("Info size is not 8-byte form: %x", body[segStart+4:segStart+12])
	}
}

func childIDs(children []struct {
	id      uint32
	payload []byte
}) []uint32 {
	ids := make([]uint32, len(children))
	for i, c := range children {
		ids[i] = c.id
	}
	return ids
}

// uval decodes a uint element payload: the length prefix doubles as the
// EBML data-size VInt (ebml_write_uint), so the payload handed over by the
// walker is the bare big-endian value bytes.
func uval(t *testing.T, payload []byte) uint64 {
	t.Helper()
	if len(payload) == 0 || len(payload) > 8 {
		t.Fatalf("uint payload len %d", len(payload))
	}
	var v uint64
	for _, b := range payload {
		v = v<<8 | uint64(b)
	}
	return v
}

// fval decodes a float element payload (bare big-endian IEEE754).
func fval(t *testing.T, payload []byte) float64 {
	t.Helper()
	switch len(payload) {
	case 4:
		var bits uint32
		for _, b := range payload {
			bits = bits<<8 | uint32(b)
		}
		return float64(math.Float32frombits(bits))
	case 8:
		var bits uint64
		for _, b := range payload {
			bits = bits<<8 | uint64(b)
		}
		return math.Float64frombits(bits)
	}
	t.Fatalf("float payload len %d: %x", len(payload), payload)
	return 0
}
