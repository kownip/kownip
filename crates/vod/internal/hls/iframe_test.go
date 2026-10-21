package hls

import (
	"testing"

	"github.com/kownip/vod/internal/media"
)

// TestBuildIframePlaylist pins the iframe playlist byte layout against the
// reference form (measured on :8001 for avc_aac.mp4): version 4,
// I-FRAMES-ONLY, ms EXTINFs, size@offset BYTERANGEs, relative seg URIs.
func TestBuildIframePlaylist(t *testing.T) {
	conf := DefaultConfig()
	tracks := []*Track{
		{MediaType: media.MediaTypeVideo, Index: 0},
		{MediaType: media.MediaTypeAudio, Index: 0},
	}
	got, err := BuildIframePlaylist(&IframeParams{
		Conf:           conf,
		TargetDuration: 4,
		Tracks:         tracks,
		Entries: []IframeEntry{
			{SegmentIndex: 0, DurationMs: 1000, Offset: 376, Size: 16920},
			{SegmentIndex: 1, DurationMs: 1021, Offset: 376, Size: 19928},
		},
	})
	if err != nil {
		t.Fatalf("BuildIframePlaylist: %v", err)
	}
	want := "#EXTM3U\n" +
		"#EXT-X-TARGETDURATION:4\n" +
		"#EXT-X-VERSION:4\n" +
		"#EXT-X-MEDIA-SEQUENCE:1\n" +
		"#EXT-X-PLAYLIST-TYPE:VOD\n" +
		"#EXT-X-I-FRAMES-ONLY\n" +
		"#EXTINF:1.000,\n" +
		"#EXT-X-BYTERANGE:16920@376\n" +
		"seg-1-v1-a1.ts\n" +
		"#EXTINF:1.021,\n" +
		"#EXT-X-BYTERANGE:19928@376\n" +
		"seg-2-v1-a1.ts\n" +
		"#EXT-X-ENDLIST\n"
	if string(got) != want {
		t.Errorf("mismatch:\n got %q\nwant %q", got, want)
	}
}

// TestBuildIframePlaylistEmpty pins the no-keyframe form: header + ENDLIST
// with no entries (m3u8_builder.c:307 skips the simulation when
// video_key_frame_count is 0).
func TestBuildIframePlaylistEmpty(t *testing.T) {
	got, err := BuildIframePlaylist(&IframeParams{Conf: DefaultConfig(), TargetDuration: 4})
	if err != nil {
		t.Fatalf("BuildIframePlaylist: %v", err)
	}
	want := "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-VERSION:4\n" +
		"#EXT-X-MEDIA-SEQUENCE:1\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-I-FRAMES-ONLY\n" +
		"#EXT-X-ENDLIST\n"
	if string(got) != want {
		t.Errorf("mismatch:\n got %q\nwant %q", got, want)
	}
}
