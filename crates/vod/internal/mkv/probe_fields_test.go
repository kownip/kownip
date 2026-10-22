package mkv

// Tests for the stage-4 "tiny" reader fields: TrackFlagDefault (0x88),
// TrackFlagForced (0x55AA), TrackName presence (Title) and Colour /
// TransferCharacteristics (0x55B0/0x55BA). These must not disturb the HLS
// label fallback, so the last case pins it explicitly.

import (
	"testing"

	"github.com/kownip/vod/internal/media"
)

func testEBMLID(id uint32) []byte {
	switch {
	case id <= 0xff:
		return []byte{byte(id)}
	case id <= 0xffff:
		return []byte{byte(id >> 8), byte(id)}
	case id <= 0xffffff:
		return []byte{byte(id >> 16), byte(id >> 8), byte(id)}
	default:
		return []byte{byte(id >> 24), byte(id >> 16), byte(id >> 8), byte(id)}
	}
}

// testEBML wraps payload in one EBML element. Sizes are 1-byte VInts, which
// is enough for these synthetic entries.
func testEBML(id uint32, payload []byte) []byte {
	if len(payload) >= 127 {
		panic("test payload too large for a 1-byte size")
	}
	out := testEBMLID(id)
	out = append(out, 0x80|byte(len(payload)))
	return append(out, payload...)
}

func testEBMLConcat(parts ...[]byte) []byte {
	var out []byte
	for _, p := range parts {
		out = append(out, p...)
	}
	return out
}

func testEBMLUint(v uint64) []byte {
	if v == 0 {
		return []byte{0}
	}
	var buf []byte
	for v > 0 {
		buf = append([]byte{byte(v)}, buf...)
		v >>= 8
	}
	return buf
}

func testVideoEntry(defaultSet bool, defaultVal uint64, name string, withName bool, forced uint64, transfer uint64) []byte {
	video := testEBML(IDTrackVideo, testEBMLConcat(
		testEBML(IDVideoPixelWidth, testEBMLUint(640)),
		testEBML(IDVideoPixelHeight, testEBMLUint(360)),
		testEBML(IDVideoColour, testEBML(IDVideoTransferCharacteristics, testEBMLUint(transfer))),
	))
	fields := [][]byte{
		testEBML(IDTrackNumber, testEBMLUint(1)),
		testEBML(IDTrackType, testEBMLUint(TrackTypeVideo)),
		testEBML(IDTrackCodecID, []byte("V_MPEG4/ISO/AVC")),
		testEBML(IDTrackCodecPrivate, []byte{0x01}),
		testEBML(IDTrackDefaultDuration, testEBMLUint(33333333)),
		testEBML(IDTrackLanguage, []byte("und")),
		testEBML(IDTrackFlagForced, testEBMLUint(forced)),
		video,
	}
	if defaultSet {
		fields = append(fields, testEBML(IDTrackFlagDefault, testEBMLUint(defaultVal)))
	}
	if withName {
		fields = append(fields, testEBML(IDTrackName, []byte(name)))
	}
	return testEBML(IDTrackEntry, testEBMLConcat(fields...))
}

// TestMKVProbeFields pins the new elements all the way through buildTracks.
func TestMKVProbeFields(t *testing.T) {
	raw, err := parseTracks(testVideoEntry(true, 1, "Main", true, 1, 16))
	if err != nil {
		t.Fatalf("parseTracks: %v", err)
	}
	if len(raw) != 1 {
		t.Fatalf("tracks = %d, want 1", len(raw))
	}
	if !raw[0].defaultFlag {
		t.Error("FlagDefault=1 was not parsed")
	}
	if !raw[0].forcedFlag {
		t.Error("FlagForced=1 was not parsed")
	}
	if !raw[0].nameSet || string(raw[0].name) != "Main" {
		t.Errorf("TrackName = %q (set=%v), want %q", raw[0].name, raw[0].nameSet, "Main")
	}
	if raw[0].transferChar != 16 {
		t.Errorf("transfer characteristics = %d, want 16", raw[0].transferChar)
	}

	tracks, err := buildTracks(raw, 1000, 12021,
		media.ParseParams{CodecsMask: ^uint64(0)}, sourceTags{})
	if err != nil {
		t.Fatalf("buildTracks: %v", err)
	}
	if len(tracks) != 1 {
		t.Fatalf("built tracks = %d, want 1", len(tracks))
	}
	got := tracks[0]
	if !got.MediaInfo.Tags.IsDefault {
		t.Error("Tags.IsDefault = false, want true")
	}
	if got.MediaInfo.Tags.Title != "Main" {
		t.Errorf("Tags.Title = %q, want %q", got.MediaInfo.Tags.Title, "Main")
	}
	if got.MediaInfo.Tags.Label != "Main" {
		t.Errorf("Tags.Label = %q, want %q", got.MediaInfo.Tags.Label, "Main")
	}
	if !got.Forced {
		t.Error("Track.Forced = false, want true")
	}
	if got.MediaInfo.Video == nil || got.MediaInfo.Video.ColourTransfer != 16 {
		t.Errorf("ColourTransfer = %+v, want 16", got.MediaInfo.Video)
	}
}

// TestMKVFlagDefaultAbsentIsTrue pins the Matroska default: FlagDefault is 1
// when the element is absent. An explicit 0 must override it.
func TestMKVFlagDefaultAbsentIsTrue(t *testing.T) {
	raw, err := parseTracks(testVideoEntry(false, 0, "", false, 0, 1))
	if err != nil {
		t.Fatalf("parseTracks: %v", err)
	}
	if !raw[0].defaultFlag {
		t.Error("absent FlagDefault = false, want the Matroska default true")
	}
	if raw[0].nameSet {
		t.Error("absent TrackName set nameSet")
	}

	raw, err = parseTracks(testVideoEntry(true, 0, "", false, 0, 1))
	if err != nil {
		t.Fatalf("parseTracks: %v", err)
	}
	if raw[0].defaultFlag {
		t.Error("explicit FlagDefault=0 = true, want false")
	}

	tracks, err := buildTracks(raw, 1000, 12021,
		media.ParseParams{CodecsMask: ^uint64(0)}, sourceTags{})
	if err != nil {
		t.Fatalf("buildTracks: %v", err)
	}
	if tracks[0].MediaInfo.Tags.IsDefault {
		t.Error("built Tags.IsDefault = true, want false")
	}
	if tracks[0].MediaInfo.Tags.Title != "" {
		t.Errorf("Title = %q without a TrackName element, want empty", tracks[0].MediaInfo.Tags.Title)
	}
	// The label must keep its old language fallback: a Probe-only title must
	// not move NAME="..." in the HLS master.
	if tracks[0].MediaInfo.Tags.Label != "und" {
		t.Errorf("Label = %q, want the unchanged language fallback %q",
			tracks[0].MediaInfo.Tags.Label, "und")
	}
}
