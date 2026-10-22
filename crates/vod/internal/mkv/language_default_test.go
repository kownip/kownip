package mkv

// Matroska defaults TrackEntry Language to "eng" when the element is absent.
// mkvmerge omits Language in that case and writes only LanguageIETF, so an
// ASS track tagged en-US must still get a non-empty label; otherwise the HLS
// and DASH manifests drop it silently.

import (
	"testing"

	"github.com/kownip/vod/internal/media"
)

const idTrackLanguageIETF = 0x22B59D

// testSubtitleEntry builds an ASS TrackEntry from the given language elements.
func testSubtitleEntry(langElems ...[]byte) []byte {
	fields := [][]byte{
		testEBML(IDTrackNumber, testEBMLUint(2)),
		testEBML(IDTrackType, testEBMLUint(TrackTypeSubtitle)),
		testEBML(IDTrackCodecID, []byte("S_TEXT/ASS")),
	}
	fields = append(fields, langElems...)
	return testEBML(IDTrackEntry, testEBMLConcat(fields...))
}

// TestMKVSubtitleDefaultLanguage pins the Matroska default: a subtitle track
// with no Language element is "eng", so it gets the English label that the
// manifests need for NAME/LANGUAGE.
func TestMKVSubtitleDefaultLanguage(t *testing.T) {
	ietfOnly := testSubtitleEntry(testEBML(idTrackLanguageIETF, []byte("en-US")))
	raw, err := parseTracks(ietfOnly)
	if err != nil {
		t.Fatalf("parseTracks: %v", err)
	}
	if got := string(raw[0].language); got != "eng" {
		t.Fatalf("raw language = %q without a Language element, want %q", got, "eng")
	}

	tracks, err := buildTracks(raw, 1000, 12021,
		media.ParseParams{CodecsMask: ^uint64(0)}, sourceTags{})
	if err != nil {
		t.Fatalf("buildTracks: %v", err)
	}
	if len(tracks) != 1 {
		t.Fatalf("built tracks = %d, want 1 (the subtitle must not be dropped)", len(tracks))
	}
	tags := tracks[0].MediaInfo.Tags
	if tags.LangStr != "eng" {
		t.Errorf("LangStr = %q, want the Matroska default %q", tags.LangStr, "eng")
	}
	if tags.Language == 0 {
		t.Error("Language id = 0, want the packed eng id")
	}
	if tags.Label != "English" {
		t.Errorf("Label = %q, want %q", tags.Label, "English")
	}

	// An explicit Language element is kept as written, including "und".
	und := testSubtitleEntry(testEBML(IDTrackLanguage, []byte("und")))
	raw, err = parseTracks(und)
	if err != nil {
		t.Fatalf("parseTracks: %v", err)
	}
	tracks, err = buildTracks(raw, 1000, 12021,
		media.ParseParams{CodecsMask: ^uint64(0)}, sourceTags{})
	if err != nil {
		t.Fatalf("buildTracks: %v", err)
	}
	if got := tracks[0].MediaInfo.Tags.LangStr; got != "und" {
		t.Errorf("explicit und: LangStr = %q, want %q", got, "und")
	}
	if got := tracks[0].MediaInfo.Tags.Label; got != "und" {
		t.Errorf("explicit und: Label = %q, want %q", got, "und")
	}
}
