// Task B1b: subtitle renditions in the HLS master.
//
// Embedded Matroska subtitle tracks are addressed with the -t<N> token, so a
// subtitle rendition's URI is index-t2.m3u8 (the side-file .vtt asset keeps
// its un-tokened index.m3u8). DEFAULT follows -dt<N>, else the container's
// Default flag, else no rendition is default (subtitles are off by default);
// a forced track gets FORCED=YES with AUTOSELECT=YES.
package hls

import (
	"strings"
	"testing"

	"github.com/kownip/vod/internal/media"
)

func subTrack(index uint32, label, lang string) *Track {
	return &Track{
		MediaType:        media.MediaTypeSubtitle,
		Index:            index,
		CodecID:          media.CodecSRT,
		CodecName:        "subrip",
		Label:            label,
		LangStr:          lang,
		EmbeddedSubtitle: true,
	}
}

func TestAppendTracksSpecEmbeddedSubtitle(t *testing.T) {
	embedded := subTrack(1, "Japanese", "jpn")
	if got, want := TracksSpec([]*Track{embedded}, false), "-t2"; got != want {
		t.Fatalf("embedded subtitle spec = %q, want %q", got, want)
	}
	// A side-file track (no token) emits nothing, as before.
	side := &Track{MediaType: media.MediaTypeSubtitle, Index: 0}
	if got := TracksSpec([]*Track{side}, false); got != "" {
		t.Fatalf("side-file subtitle spec = %q, want empty", got)
	}
}

func TestMasterSubtitleRenditions(t *testing.T) {
	v := vTrack(0)
	a := aTrack(0)
	en := subTrack(0, "English", "eng")
	jp := subTrack(1, "Japanese", "jpn")
	jp.Forced = true

	got, err := BuildMasterPlaylist(&MasterParams{
		Conf: DefaultConfig(), Tracks: []*Track{v, a, en, jp},
		Container: ContainerFMP4, MediaTypeVOD: true, ClipCount: 1,
	})
	if err != nil {
		t.Fatal(err)
	}
	s := string(got)
	for _, want := range []string{
		`#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="subs",NAME="English",LANGUAGE="eng",AUTOSELECT=NO,DEFAULT=NO,URI="index-t1.m3u8"`,
		`#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="subs",NAME="Japanese",LANGUAGE="jpn",AUTOSELECT=YES,DEFAULT=NO,FORCED=YES,URI="index-t2.m3u8"`,
		`,SUBTITLES="subs"`,
	} {
		if !strings.Contains(s, want) {
			t.Errorf("master missing %q:\n%s", want, s)
		}
	}

	// -dt<N> wins over the container flags.
	got, err = BuildMasterPlaylist(&MasterParams{
		Conf: DefaultConfig(), Tracks: []*Track{v, a, en, jp},
		Container: ContainerFMP4, MediaTypeVOD: true, ClipCount: 1,
		DefaultSubtitle: 1,
	})
	if err != nil {
		t.Fatal(err)
	}
	s = string(got)
	if !strings.Contains(s, `NAME="English",LANGUAGE="eng",AUTOSELECT=YES,DEFAULT=YES,URI="index-t1.m3u8"`) {
		t.Errorf("-dt1 must make English default:\n%s", s)
	}
	if strings.Contains(s, `NAME="Japanese",LANGUAGE="jpn",AUTOSELECT=YES,DEFAULT=YES`) {
		t.Errorf("-dt1 must not leave Japanese default:\n%s", s)
	}

	// A container Default flag is honoured when no dt token is given.
	def := subTrack(0, "English", "eng")
	def.DefaultSet = true
	def.IsDefault = true
	got, err = BuildMasterPlaylist(&MasterParams{
		Conf: DefaultConfig(), Tracks: []*Track{v, a, def, jp},
		Container: ContainerFMP4, MediaTypeVOD: true, ClipCount: 1,
	})
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(got), `NAME="English",LANGUAGE="eng",AUTOSELECT=YES,DEFAULT=YES,URI="index-t1.m3u8"`) {
		t.Errorf("container default must make English default:\n%s", got)
	}

	// A subtitle-only request yields no variant: the master refuses it.
	if _, err := BuildMasterPlaylist(&MasterParams{
		Conf: DefaultConfig(), Tracks: []*Track{en},
		Container: ContainerFMP4, MediaTypeVOD: true, ClipCount: 1,
	}); err == nil {
		t.Fatal("subtitle-only master must fail (no audio/video tracks)")
	}
}
