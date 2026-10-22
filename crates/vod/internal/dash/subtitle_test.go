// Task B1b: DASH text AdaptationSets for embedded Matroska subtitles.
//
// An embedded track is addressed by the -t<N> token, so its whole-file
// Representation is <BaseURL>sub-t2.vtt</BaseURL>; a side-file .vtt asset
// keeps the reference's un-tokened sub-.vtt URL (pinned by snapshots) and
// gains no Role element. The MPD duration is the media duration and never
// follows a subtitle track's own extent.
package dash

import (
	"strings"
	"testing"

	"github.com/kownip/vod/internal/media"
)

func embeddedSubtitleTrack(index uint32, token, label, lang, rfcLang string) Track {
	t := Track{
		Info: media.MediaInfo{
			MediaType:      media.MediaTypeSubtitle,
			CodecID:        media.CodecSRT,
			Timescale:      media.DASHTimescale,
			DurationMillis: 12000,
			Bitrate:        1,
			Tags:           media.Tags{LangStr: lang, Label: label},
		},
		Index:         index,
		RFC5646Lang:   rfcLang,
		SubtitleToken: token,
	}
	return t
}

func TestEmbeddedSubtitleAdaptationSets(t *testing.T) {
	en := embeddedSubtitleTrack(0, "t1", "English", "eng", "en")
	jp := embeddedSubtitleTrack(1, "t2", "Japanese", "jpn", "jpn")
	in := singleClipInput([]Track{en, jp}, 12000)
	got, err := BuildMPD(DefaultConfig(), testSegConf(), "", in)
	if err != nil {
		t.Fatal(err)
	}
	for _, want := range []string{
		"      <Representation\n" +
			"          id=\"textstream_en_0\"\n" +
			"          bandwidth=\"0\">\n" +
			"        <BaseURL>sub-t1.vtt</BaseURL>\n" +
			"      </Representation>\n" +
			"    </AdaptationSet>\n",
		"<BaseURL>sub-t2.vtt</BaseURL>",
		`<Role schemeIdUri="urn:mpeg:dash:role:2011" value="subtitle"/>`,
		"mediaPresentationDuration=\"PT12.000S\"",
	} {
		if !strings.Contains(got, want) {
			t.Errorf("MPD missing %q:\n%s", want, got)
		}
	}
	if strings.Count(got, `<Role `) != 2 {
		t.Errorf("one Role per text set expected:\n%s", got)
	}

	// TestEmbeddedSubtitleDefaultOrders: -dt2 moves the Japanese text set to
	// the first text position while every set stays listed.
	in.DefaultSubtitleTrack = 1
	got, err = BuildMPD(DefaultConfig(), testSegConf(), "", in)
	if err != nil {
		t.Fatal(err)
	}
	enPos := strings.Index(got, "sub-t1.vtt")
	jpPos := strings.Index(got, "sub-t2.vtt")
	if enPos < 0 || jpPos < 0 || jpPos > enPos {
		t.Errorf("-dt2 must put sub-t2.vtt before sub-t1.vtt:\n%s", got)
	}
}

// TestSideFileSubtitleStayUntokened pins the snapshot-sensitive side-file
// shape: no t token, no Role.
func TestSideFileSubtitleStayUntokened(t *testing.T) {
	side := Track{Info: media.MediaInfo{MediaType: media.MediaTypeSubtitle, CodecID: media.CodecWebVTT}}
	side.Info.Tags.LangStr = "en"
	side.Info.Tags.Label = "English"
	side.RFC5646Lang = "eng"
	got, err := BuildMPD(DefaultConfig(), testSegConf(), "", singleClipInput([]Track{side}, 12000))
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(got, "<BaseURL>sub-.vtt</BaseURL>") {
		t.Errorf("side-file URL must stay un-tokened:\n%s", got)
	}
	if strings.Contains(got, "<Role ") {
		t.Errorf("the pinned side-file MPD gains no Role:\n%s", got)
	}
}

// TestMPDDurationIgnoresSubtitleExtent pins that a subtitle track with a
// larger DurationMillis cannot stretch mediaPresentationDuration.
func TestMPDDurationIgnoresSubtitleExtent(t *testing.T) {
	sub := embeddedSubtitleTrack(0, "t1", "English", "eng", "en")
	sub.Info.DurationMillis = 60000
	in := singleClipInput([]Track{sub}, 12000)
	got, err := BuildMPD(DefaultConfig(), testSegConf(), "", in)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(got, "mediaPresentationDuration=\"PT12.000S\"") {
		t.Errorf("MPD duration followed the subtitle extent:\n%s", got)
	}
}
