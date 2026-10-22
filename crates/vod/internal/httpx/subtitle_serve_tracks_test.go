// Task B1b: embedded text subtitle tracks enter the served track set subject
// to the request masks. The asset is fabricated, so this covers the mask
// matrix (and the image-based exclusion) without ffmpeg; the end-to-end tests
// with a real MKV live in the root package.
//
// Rules under test (docs/plans/embedded-subtitles-design.md, phase B1b):
//   - no t token on a manifest request: every subtitle track is listed, like
//     audio;
//   - a t token: only the named subtitle track, and (like v/a) it clears the
//     other types' masks;
//   - an image-based track (PGS) and a text track without a converted Doc are
//     never served;
//   - an -dt token names a default but keeps every track listed;
//   - an HLS media playlist is A/V-only unless the request selects nothing
//     else (the subtitle rendition has its own index-tN.m3u8).
package httpx

import (
	"testing"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/subtitles"
)

func unitTrack(mt media.MediaType, index uint32, codecID media.CodecID) media.Track {
	info := media.MediaInfo{
		MediaType:       mt,
		Timescale:       1000,
		FramesTimescale: 1000,
		FullDuration:    10000,
		Duration:        10000,
		DurationMillis:  10000,
		CodecID:         codecID,
	}
	return media.Track{MediaInfo: info, Index: index}
}

// subtitleAsset is an MKV with one video, one audio, three convertible text
// subtitle tracks (SRT, SRT forced, ASS) and one image-based PGS track without
// a Doc.
func subtitleAsset() *Asset {
	doc := &subtitles.Doc{
		Header:     subtitles.DocHeader,
		DurationMs: 4000,
		Cues:       []subtitles.Cue{{StartMs: 500, EndMs: 2000, Tail: "\nhello\n\n"}},
	}
	return &Asset{
		Format: media.FormatIDMKV,
		Tracks: []media.Track{
			unitTrack(media.MediaTypeVideo, 0, media.CodecAVC),
			unitTrack(media.MediaTypeAudio, 0, media.CodecAAC),
			unitTrack(media.MediaTypeSubtitle, 0, media.CodecSRT),
			unitTrack(media.MediaTypeSubtitle, 1, media.CodecSRT),
			unitTrack(media.MediaTypeSubtitle, 2, media.CodecASS),
			unitTrack(media.MediaTypeSubtitle, 3, media.CodecPGS),
		},
		SubDocs: map[int]*subtitles.Doc{2: doc, 3: doc, 4: doc},
	}
}

// servedKeys renders the served set as "t<type>:<index>" for comparison.
func servedKeys(t *testing.T, engine *Engine, asset *Asset, uri string) []string {
	t.Helper()
	route, err := ParseRoute(uri)
	if err != nil {
		t.Fatalf("ParseRoute(%q): %v", uri, err)
	}
	tracks, err := engine.ServeTracks(route, asset)
	if err != nil {
		t.Fatalf("ServeTracks(%q): %v", uri, err)
	}
	out := make([]string, len(tracks))
	for i := range tracks {
		var typ string
		switch tracks[i].MediaInfo.MediaType {
		case media.MediaTypeVideo:
			typ = "v"
		case media.MediaTypeAudio:
			typ = "a"
		case media.MediaTypeSubtitle:
			typ = "s"
		}
		out[i] = typ + string(rune('0'+tracks[i].Index))
	}
	return out
}

func TestServeTracksEmbeddedSubtitles(t *testing.T) {
	engine := &Engine{}
	asset := subtitleAsset()

	cases := []struct {
		uri  string
		want []string
	}{
		// Every track listed without a t token (the master selects all).
		{"/hls/avc_aac.mkv/master.m3u8", []string{"v0", "a0", "s0", "s1", "s2"}},
		{"/dash/avc_aac.mkv/manifest.mpd", []string{"v0", "a0", "s0", "s1", "s2"}},
		// dt marks a default and keeps everything listed.
		{"/hls/avc_aac.mkv/master-dt2.m3u8", []string{"v0", "a0", "s0", "s1", "s2"}},
		{"/dash/avc_aac.mkv/manifest-dt2.mpd", []string{"v0", "a0", "s0", "s1", "s2"}},
		// A t token selects one subtitle and clears the A/V masks.
		{"/hls/avc_aac.mkv/master-t2.m3u8", []string{"s1"}},
		{"/hls/avc_aac.mkv/master-v1-a1-t2.m3u8", []string{"v0", "a0", "s1"}},
		{"/dash/avc_aac.mkv/manifest-t2.mpd", []string{"s1"}},
		// t0 selects all (convertible) subtitle tracks.
		{"/hls/avc_aac.mkv/master-t0.m3u8", []string{"s0", "s1", "s2"}},
		// The subtitle rendition playlist addresses one track.
		{"/hls/avc_aac.mkv/index-t2.m3u8", []string{"s1"}},
		{"/hls/avc_aac.mkv/seg-1-t2.vtt", []string{"s1"}},
		{"/dash/avc_aac.mkv/sub-t2.vtt", []string{"s1"}},
		// An A/V media playlist and A/V segment never carry a subtitle.
		{"/hls/avc_aac.mkv/index-v1-a1.m3u8", []string{"v0", "a0"}},
		{"/hls/avc_aac.mkv/seg-1-v1-a1.m4s", []string{"v0", "a0"}},
		{"/hls/avc_aac.mkv/init-v1-a1.mp4", []string{"v0", "a0"}},
		{"/dash/avc_aac.mkv/fragment-1-v1-x3.m4s", []string{"v0"}},
	}
	for _, tc := range cases {
		got := servedKeys(t, engine, asset, tc.uri)
		if len(got) != len(tc.want) {
			t.Errorf("%s: served %v, want %v", tc.uri, got, tc.want)
			continue
		}
		for i := range got {
			if got[i] != tc.want[i] {
				t.Errorf("%s: served %v, want %v", tc.uri, got, tc.want)
				break
			}
		}
	}
}

func TestServeTracksSubtitleTokenErrors(t *testing.T) {
	engine := &Engine{}
	asset := subtitleAsset()

	// A t/dt number past the type is a 400 once the asset is known.
	for _, uri := range []string{
		"/hls/avc_aac.mkv/master-t99.m3u8",
		"/hls/avc_aac.mkv/master-dt9.m3u8",
		"/dash/avc_aac.mkv/manifest-dt9.mpd",
		// An image-based track has a Number, but no Doc: dt3 names it and
		// must fail the same way as a track that does not exist.
		"/hls/avc_aac.mkv/master-dt4.m3u8",
	} {
		route, err := ParseRoute(uri)
		if err != nil {
			t.Fatalf("ParseRoute(%q): %v", uri, err)
		}
		if _, err := engine.ServeTracks(route, asset); err == nil || StatusCode(err) != 400 {
			t.Errorf("%s: error = %v, want 400", uri, err)
		}
	}

	// An asset without any convertible subtitle track: a t token matches
	// nothing and is a 400 for a manifest.
	noSubs := &Asset{Format: media.FormatIDMKV, Tracks: asset.Tracks[:2]}
	route, err := ParseRoute("/hls/avc_aac.mkv/master-t1.m3u8")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := engine.ServeTracks(route, noSubs); err == nil || StatusCode(err) != 400 {
		t.Fatalf("t1 on a file without subtitles: error = %v, want 400", err)
	}
}

// TestServeTracksSideFileSubtitlesUnchanged pins the side-file behaviour:
// the WebVTT asset's one track ignores masks and URI tokens exactly as before
// (its URLs stay un-tokened).
func TestServeTracksSideFileSubtitlesUnchanged(t *testing.T) {
	engine := &Engine{}
	asset := &Asset{
		Format:   media.FormatIDWebVTT,
		Tracks:   []media.Track{unitTrack(media.MediaTypeSubtitle, 0, media.CodecWebVTT)},
		Subtitle: &subtitles.Doc{Header: subtitles.DocHeader},
	}
	for _, uri := range []string{
		"/hls/subs.vtt/index-v1-a1.m3u8",
		"/hls/subs.vtt/index.m3u8",
		"/dash/subs.vtt/sub-.vtt",
	} {
		route, err := ParseRoute(uri)
		if err != nil {
			t.Fatalf("ParseRoute(%q): %v", uri, err)
		}
		tracks, err := engine.ServeTracks(route, asset)
		if err != nil {
			t.Fatalf("ServeTracks(%q): %v", uri, err)
		}
		if len(tracks) != 1 || tracks[0].MediaInfo.MediaType != media.MediaTypeSubtitle {
			t.Fatalf("%s: served %+v, want the single side-file subtitle", uri, tracks)
		}
	}
}
