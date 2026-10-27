// Transcode naming (B6): a -q token rides after the track tokens of every URL
// a transcoded stream emits, and a master variant advertises the encoder's
// band rather than the source bitrate. The zero value of the new Track fields
// keeps every remux playlist byte-identical (pinned below and by the goldens).
package hls

import (
	"strings"
	"testing"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/segment"
)

// transcodedTracks returns the synthetic track view of a transcoded variant:
// one output video track carrying the muxed CODECS and bandwidth, plus the
// source audio track that only contributes its -a<N> token.
func transcodedTracks() (*Track, *Track) {
	v := &Track{
		MediaType: media.MediaTypeVideo, Index: 0, CodecID: media.CodecAVC,
		CodecName: "avc1.640029", Width: 1280, Height: 720,
		Timescale: 15360, MinFrameDuration: 512, TransferChr: 1,
		BandwidthOverride: 4576000, CodecsOverride: "avc1.640029,mp4a.40.2",
		TranscodeToken: "qh720r3000",
	}
	a := &Track{
		MediaType: media.MediaTypeAudio, Index: 1, CodecID: media.CodecAAC,
		CodecName: "mp4a.40.2", TranscodeToken: "qh720r3000",
	}
	return v, a
}

func TestTracksSpecTranscodeToken(t *testing.T) {
	v, a := transcodedTracks()
	// Both A/V tracks carry the token; it appears exactly once, last.
	if got, want := TracksSpec([]*Track{v, a}, false), "-v1-a2-qh720r3000"; got != want {
		t.Fatalf("TracksSpec = %q, want %q", got, want)
	}
	sub := subTrack(2, "English", "eng")
	sub.TranscodeToken = "qh720r3000"
	if got, want := TracksSpec([]*Track{sub}, false), "-t3-qh720r3000"; got != want {
		t.Fatalf("subtitle TracksSpec = %q, want %q", got, want)
	}
	// A remux track has no token: the spelling is unchanged.
	if got, want := TracksSpec([]*Track{vTrack(0), aTrack(0)}, false), "-v1-a1"; got != want {
		t.Fatalf("remux TracksSpec = %q, want %q", got, want)
	}
}

func TestBuildIndexPlaylistTranscode(t *testing.T) {
	v, a := transcodedTracks()
	got, err := BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerMPEGTS,
		Set:                PlaylistSet{Tracks: []*Track{v, a}, MediaTypeVOD: true, PresentationEnd: true},
		Durations:          transcodeDurations(12000, 4000),
		MaxSegmentDuration: 4000,
	})
	if err != nil {
		t.Fatal(err)
	}
	want := "#EXTM3U\n" +
		"#EXT-X-TARGETDURATION:4\n" +
		"#EXT-X-ALLOW-CACHE:YES\n" +
		"#EXT-X-PLAYLIST-TYPE:VOD\n" +
		"#EXT-X-VERSION:3\n" +
		"#EXT-X-MEDIA-SEQUENCE:1\n" +
		"#EXTINF:4.000,\nseg-1-v1-a2-qh720r3000.ts\n" +
		"#EXTINF:4.000,\nseg-2-v1-a2-qh720r3000.ts\n" +
		"#EXTINF:4.000,\nseg-3-v1-a2-qh720r3000.ts\n" +
		"#EXT-X-ENDLIST\n"
	if string(got) != want {
		t.Errorf("mismatch:\n got:\n%s\nwant:\n%s", got, want)
	}

	// A subtitle rendition playlist lists .vtt segments carrying the token.
	sub := subTrack(2, "English", "eng")
	sub.TranscodeToken = "qh720r3000"
	got, err = BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerMPEGTS,
		Set:                PlaylistSet{Tracks: []*Track{sub}, MediaTypeVOD: true, PresentationEnd: true},
		Durations:          transcodeDurations(8000, 4000),
		MaxSegmentDuration: 4000,
	})
	if err != nil {
		t.Fatal(err)
	}
	for _, want := range []string{
		"seg-1-t3-qh720r3000.vtt\n",
		"seg-2-t3-qh720r3000.vtt\n",
	} {
		if !strings.Contains(string(got), want) {
			t.Errorf("rendition playlist missing %q:\n%s", want, got)
		}
	}
}

// TestBuildIndexPlaylistTranscodeFMP4 pins the fMP4 spelling of a transcoded
// stream (B6c): the init carries the token in its name because the segments do,
// the MAP sits before the first segment, and the version is the fMP4 one. The
// builder needs no change for this — TracksSpec already names both — so the
// test guards the combination.
func TestBuildIndexPlaylistTranscodeFMP4(t *testing.T) {
	v, a := transcodedTracks()
	got, err := BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerFMP4,
		Set:                PlaylistSet{Tracks: []*Track{v, a}, MediaTypeVOD: true, PresentationEnd: true},
		Durations:          transcodeDurations(12000, 4000),
		MaxSegmentDuration: 4000,
	})
	if err != nil {
		t.Fatal(err)
	}
	want := "#EXTM3U\n" +
		"#EXT-X-TARGETDURATION:4\n" +
		"#EXT-X-ALLOW-CACHE:YES\n" +
		"#EXT-X-PLAYLIST-TYPE:VOD\n" +
		"#EXT-X-VERSION:6\n" +
		"#EXT-X-MEDIA-SEQUENCE:1\n" +
		"#EXT-X-MAP:URI=\"init-v1-a2-qh720r3000.mp4\"\n" +
		"#EXTINF:4.000,\nseg-1-v1-a2-qh720r3000.m4s\n" +
		"#EXTINF:4.000,\nseg-2-v1-a2-qh720r3000.m4s\n" +
		"#EXTINF:4.000,\nseg-3-v1-a2-qh720r3000.m4s\n" +
		"#EXT-X-ENDLIST\n"
	if string(got) != want {
		t.Errorf("mismatch:\n got:\n%s\nwant:\n%s", got, want)
	}
}

// TestBuildMasterPlaylistTranscodeContainerInert: the location's container does
// not change the master. The variant and the renditions carry the -q token, and
// the encoder's CODECS/BANDWIDTH are the same bytes either way, so a player
// switching the location does not renegotiate the stream.
func TestBuildMasterPlaylistTranscodeContainerInert(t *testing.T) {
	v, a := transcodedTracks()
	sub := subTrack(2, "English", "eng")
	sub.TranscodeToken = "qh720r3000"
	build := func(container ContainerFormat) []byte {
		t.Helper()
		out, err := BuildMasterPlaylist(&MasterParams{
			Conf: DefaultConfig(), Tracks: []*Track{v, a, sub},
			Container: container, MediaTypeVOD: true, ClipCount: 1,
		})
		if err != nil {
			t.Fatal(err)
		}
		return out
	}
	ts, fmp4 := build(ContainerMPEGTS), build(ContainerFMP4)
	if string(ts) != string(fmp4) {
		t.Errorf("master differs by container:\n--- mpegts ---\n%s\n--- fmp4 ---\n%s", ts, fmp4)
	}
	s := string(fmp4)
	for _, want := range []string{
		"index-v1-a2-qh720r3000.m3u8\n",
		`URI="index-t3-qh720r3000.m3u8"`,
	} {
		if !strings.Contains(s, want) {
			t.Errorf("fMP4 master missing %q:\n%s", want, s)
		}
	}
	if strings.Contains(s, "EXT-X-MAP") {
		t.Errorf("a master playlist carries no MAP:\n%s", s)
	}
}

// TestBuildIndexPlaylistTranscodeFMP4SubtitleRendition: a .vtt rendition under
// hlsfmp4 stays a subtitle playlist (no MAP, version 3) with the token in the
// segment names; the fMP4 container never leaks into a text rendition.
func TestBuildIndexPlaylistTranscodeFMP4SubtitleRendition(t *testing.T) {
	sub := subTrack(2, "English", "eng")
	sub.TranscodeToken = "qh720r3000"
	got, err := BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerFMP4,
		Set:                PlaylistSet{Tracks: []*Track{sub}, MediaTypeVOD: true, PresentationEnd: true},
		Durations:          transcodeDurations(8000, 4000),
		MaxSegmentDuration: 4000,
	})
	if err != nil {
		t.Fatal(err)
	}
	s := string(got)
	if strings.Contains(s, "EXT-X-MAP") {
		t.Errorf("subtitle rendition carries a MAP:\n%s", s)
	}
	for _, want := range []string{"#EXT-X-VERSION:3\n", "seg-1-t3-qh720r3000.vtt\n"} {
		if !strings.Contains(s, want) {
			t.Errorf("rendition playlist missing %q:\n%s", want, s)
		}
	}
}

func TestBuildMasterPlaylistTranscode(t *testing.T) {
	v, a := transcodedTracks()
	sub := subTrack(2, "English", "eng")
	sub.TranscodeToken = "qh720r3000"
	got, err := BuildMasterPlaylist(&MasterParams{
		Conf: DefaultConfig(), Tracks: []*Track{v, a, sub},
		Container: ContainerMPEGTS, MediaTypeVOD: true, ClipCount: 1,
	})
	if err != nil {
		t.Fatal(err)
	}
	s := string(got)
	for _, want := range []string{
		"#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=4576000,RESOLUTION=1280x720," +
			"FRAME-RATE=30.000,CODECS=\"avc1.640029,mp4a.40.2\",VIDEO-RANGE=SDR,SUBTITLES=\"subs\"\n" +
			"index-v1-a2-qh720r3000.m3u8\n",
		`URI="index-t3-qh720r3000.m3u8"`,
		`,SUBTITLES="subs"`,
	} {
		if !strings.Contains(s, want) {
			t.Errorf("master missing %q:\n%s", want, s)
		}
	}
	if n := strings.Count(s, "#EXT-X-STREAM-INF"); n != 1 {
		t.Errorf("master has %d variants, want one:\n%s", n, s)
	}
	if strings.Contains(s, "I-FRAME-STREAM-INF") {
		t.Errorf("a transcoded master must not advertise iframe variants:\n%s", s)
	}
}

// TestTranscodeFieldsAreInert pins that the new Track fields do not change a
// remux playlist: every field's zero value must reproduce the old bytes.
func TestTranscodeFieldsAreInert(t *testing.T) {
	durs := indexDurations()
	plain, err := BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerMPEGTS,
		Set:       PlaylistSet{Tracks: []*Track{vTrack(0), aTrack(0)}, MediaTypeVOD: true, PresentationEnd: true},
		Durations: durs, MaxSegmentDuration: 4000,
	})
	if err != nil {
		t.Fatal(err)
	}
	// Same inputs, freshly built with an explicit empty token: identical.
	v, a := vTrack(0), aTrack(0)
	v.TranscodeToken, a.TranscodeToken = "", ""
	got, err := BuildIndexPlaylist(&IndexParams{
		Conf: DefaultConfig(), Container: ContainerMPEGTS,
		Set:       PlaylistSet{Tracks: []*Track{v, a}, MediaTypeVOD: true, PresentationEnd: true},
		Durations: durs, MaxSegmentDuration: 4000,
	})
	if err != nil {
		t.Fatal(err)
	}
	if string(got) != string(plain) {
		t.Errorf("empty transcode fields changed the index playlist:\n%s\nvs\n%s", got, plain)
	}

	mp, err := BuildMasterPlaylist(&MasterParams{
		Conf: DefaultConfig(), Tracks: []*Track{vTrack(0), aTrack(0)},
		Container: ContainerMPEGTS, MediaTypeVOD: true, ClipCount: 1,
	})
	if err != nil {
		t.Fatal(err)
	}
	v2, a2 := vTrack(0), aTrack(0)
	v2.BandwidthOverride, v2.CodecsOverride = 0, ""
	mp2, err := BuildMasterPlaylist(&MasterParams{
		Conf: DefaultConfig(), Tracks: []*Track{v2, a2},
		Container: ContainerMPEGTS, MediaTypeVOD: true, ClipCount: 1,
	})
	if err != nil {
		t.Fatal(err)
	}
	if string(mp2) != string(mp) {
		t.Errorf("empty override fields changed the master playlist:\n%s\nvs\n%s", mp2, mp)
	}
}

// transcodeDurations is the fixed-grid playlist form the server builds from
// spec.BaseOffsetMS and the encoder's segment duration: N-1 nominal segments
// and a shorter last one.
func transcodeDurations(totalMS, segMS uint64) *segment.SegmentDurations {
	n := int((totalMS-1)/segMS + 1)
	d := &segment.SegmentDurations{Timescale: 1000, SegmentCount: uint32(n), Duration: totalMS}
	if n > 1 {
		d.Items = append(d.Items, segment.SegmentDurationItem{
			SegmentIndex: 0, RepeatCount: uint32(n - 1), Duration: segMS,
		})
	}
	last := totalMS - uint64(n-1)*segMS
	d.Items = append(d.Items, segment.SegmentDurationItem{
		SegmentIndex: uint32(n - 1), RepeatCount: 1, Duration: last,
	})
	return d
}
