// Location is a pure string builder (stage 5b): the track selection travels
// in the URL, so a signed link and the manifest it names agree without state.
package vod

import (
	"context"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/httpx/server"
	"github.com/kownip/vod/internal/source"
)

func TestLocation(t *testing.T) {
	hlsFMP4 := Target{Protocol: ProtocolHLS, Packager: PackagerFMP4}
	hlsTS := Target{Protocol: ProtocolHLS, Packager: PackagerMPEGTS}
	dashFMP4 := Target{Protocol: ProtocolDASH, Packager: PackagerFMP4}
	dashWebM := Target{Protocol: ProtocolDASH, Packager: PackagerWebM}

	cases := []struct {
		name   string
		id     string
		target Target
		want   string
	}{
		{"hls fmp4", "9f3a", hlsFMP4, "hlsfmp4/9f3a/master.m3u8"},
		{"hls mpegts", "9f3a", hlsTS, "hls/9f3a/master.m3u8"},
		{"dash fmp4", "9f3a", dashFMP4, "dash/9f3a/manifest.mpd"},
		{"dash webm", "9f3a", dashWebM, "dash/9f3a/manifest.mpd"},
		{
			"only selected video and audio", "9f3a",
			Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Video: 1, Audio: 2, OnlySelected: true},
			"hlsfmp4/9f3a/master-v1-a2.m3u8",
		},
		{
			"only selected audio (video zero omits the token)", "9f3a",
			Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Audio: 2, OnlySelected: true},
			"hlsfmp4/9f3a/master-a2.m3u8",
		},
		{
			"only selected video (audio zero omits the token)", "9f3a",
			Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Video: 1, OnlySelected: true},
			"hlsfmp4/9f3a/master-v1.m3u8",
		},
		{
			"only selected, all zero", "9f3a",
			Target{Protocol: ProtocolDASH, Packager: PackagerFMP4, OnlySelected: true},
			"dash/9f3a/manifest.mpd",
		},
		{
			"default audio token", "9f3a",
			Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Audio: 2},
			"hlsfmp4/9f3a/master-da2.m3u8",
		},
		{
			"default audio with video", "9f3a",
			Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Video: 1, Audio: 2},
			"hlsfmp4/9f3a/master-v1-da2.m3u8",
		},
		{
			"dash default audio", "9f3a",
			Target{Protocol: ProtocolDASH, Packager: PackagerFMP4, Audio: 2},
			"dash/9f3a/manifest-da2.mpd",
		},
		{
			"only selected subtitle", "9f3a",
			Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Video: 1, Audio: 2, Subtitle: 3, OnlySelected: true},
			"hlsfmp4/9f3a/master-v1-a2-t3.m3u8",
		},
		{
			"only selected subtitle without a/v", "9f3a",
			Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Subtitle: 2, OnlySelected: true},
			"hlsfmp4/9f3a/master-t2.m3u8",
		},
		{
			"default subtitle token", "9f3a",
			Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Subtitle: 2},
			"hlsfmp4/9f3a/master-dt2.m3u8",
		},
		{
			"default subtitle with video", "9f3a",
			Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Video: 1, Subtitle: 2},
			"hlsfmp4/9f3a/master-v1-dt2.m3u8",
		},
		{
			"dash default subtitle", "9f3a",
			Target{Protocol: ProtocolDASH, Packager: PackagerFMP4, Subtitle: 2},
			"dash/9f3a/manifest-dt2.mpd",
		},
		{
			"dash only selected subtitle", "9f3a",
			Target{Protocol: ProtocolDASH, Packager: PackagerFMP4, Subtitle: 2, OnlySelected: true},
			"dash/9f3a/manifest-t2.mpd",
		},
		{
			"escaped id", "a/b c",
			hlsFMP4,
			"hlsfmp4/a%2Fb%20c/master.m3u8",
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got, err := Location(tc.id, tc.target)
			if err != nil {
				t.Fatalf("Location: %v", err)
			}
			if got != tc.want {
				t.Errorf("Location = %q, want %q", got, tc.want)
			}
			if strings.HasPrefix(got, "/") {
				t.Errorf("Location must be relative without a leading slash: %q", got)
			}
		})
	}
}

func TestLocationErrors(t *testing.T) {
	valid := Target{Protocol: ProtocolHLS, Packager: PackagerFMP4}

	for _, tc := range []struct {
		name   string
		id     string
		target Target
	}{
		{"hls webm has no muxer", "id", Target{Protocol: ProtocolHLS, Packager: PackagerWebM}},
		{"dash mpegts has no muxer", "id", Target{Protocol: ProtocolDASH, Packager: PackagerMPEGTS}},
		{"unknown protocol", "id", Target{Protocol: "auto", Packager: PackagerFMP4}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			_, err := Location(tc.id, tc.target)
			if !errors.Is(err, ErrUnsupportedFormat) {
				t.Fatalf("Location error = %v, want ErrUnsupportedFormat", err)
			}
		})
	}

	for _, tc := range []struct {
		name   string
		target Target
	}{
		{"negative video", Target{Protocol: valid.Protocol, Packager: valid.Packager, Video: -1}},
		{"negative audio", Target{Protocol: valid.Protocol, Packager: valid.Packager, Audio: -1}},
		{"negative subtitle", Target{Protocol: valid.Protocol, Packager: valid.Packager, Subtitle: -1}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			_, err := Location("id", tc.target)
			if err == nil {
				t.Fatal("Location accepted a negative track number")
			}
			if errors.Is(err, ErrUnsupportedFormat) {
				t.Fatalf("negative number reported as an unsupported format: %v", err)
			}
			if !strings.Contains(err.Error(), "negative") {
				t.Errorf("error does not mention the negative number: %v", err)
			}
		})
	}

	// Subtitle zero is simply "none".
	if _, err := Location("id", Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Subtitle: 0}); err != nil {
		t.Errorf("Subtitle 0 must be ignored: %v", err)
	}
}

// Stage 5b conformance: for every corpus file, every valid (protocol,
// packager) target and every audio selection, the URL Location builds must
// answer 200 exactly when CanServe says the Target is OK.
//
// The known G-gap cells from capabilities_test.go are excluded
// from the equivalence (stage 5 already asserts them once); here they are
// only checked for "still disagreeing", so fixing the handler forces the
// entry's removal rather than silently changing the meaning of this test.

// audioTrackNumbers returns the per-type Numbers of the audio tracks, in
// order. Zero audio tracks yields an empty slice (then only Audio=0, "no
// selection", is exercised).
func audioTrackNumbers(info *MediaInfo) []int {
	var out []int
	for i := range info.Tracks {
		if info.Tracks[i].Type == TrackAudio {
			out = append(out, info.Tracks[i].Number)
		}
	}
	return out
}

// subtitleTrackNumbers returns the per-type Numbers of the subtitle tracks, in
// order. Zero subtitle tracks yields an empty slice, so a Target with a
// subtitle selection is only exercised where one can name it (task B1b-2).
func subtitleTrackNumbers(info *MediaInfo) []int {
	var out []int
	for i := range info.Tracks {
		if info.Tracks[i].Type == TrackSubtitle {
			out = append(out, info.Tracks[i].Number)
		}
	}
	return out
}

// firstTrackNumber returns the first Number of typ, or 0 when the asset has no
// track of that type.
func firstTrackNumber(info *MediaInfo, typ TrackType) int {
	for i := range info.Tracks {
		if info.Tracks[i].Type == typ {
			return info.Tracks[i].Number
		}
	}
	return 0
}

func TestLocationConformance(t *testing.T) {
	dir, err := filepath.Abs(filepath.Join("tests", "corpus", "files"))
	if err != nil {
		t.Fatal(err)
	}
	engine, err := httpx.NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatalf("NewEngine: %v", err)
	}
	h := server.New(engine, slog.New(slog.NewTextHandler(io.Discard, nil))).Mux()

	gapSeen := map[string]bool{}
	gapTested := map[string]bool{}

	for _, name := range conformanceFiles {
		name := name
		t.Run(name, func(t *testing.T) {
			if _, err := os.Stat(filepath.Join(dir, name)); err != nil {
				t.Skipf("corpus file missing: %v", err)
			}
			asset, version, err := engine.ProbeAsset(context.Background(), name)
			if err != nil {
				// Unprobeable corpus file (backlog G5/G6): no verdict and no
				// Location to compare, so this test has nothing to say about it.
				t.Skipf("Probe fails as documented: %v", err)
			}
			info := mediaInfoFromAsset(asset, version)
			audio := audioTrackNumbers(info)
			subs := subtitleTrackNumbers(info)

			for _, target := range conformanceTargets {
				cell := cellName(name, target)
				gap, known := conformanceGaps[cell]
				if known {
					gapTested[cell] = true
				}
				// Audio 0 is "no selection" and is exercised in addition to
				// every real Number: a file without audio only has that case.
				for _, only := range []bool{true, false} {
					for a := 0; a <= len(audio); a++ {
						tgt := target
						tgt.Audio = a
						tgt.OnlySelected = only

						verdict, err := CanServe(info, tgt)
						if err != nil {
							t.Errorf("%s: CanServe(audio=%d only=%v): %v", cell, a, only, err)
							continue
						}
						loc, err := Location(name, tgt)
						if err != nil {
							t.Errorf("%s: Location(audio=%d only=%v): %v", cell, a, only, err)
							continue
						}
						status, _ := conformanceFetch(h, conformanceHost+"/"+loc)
						served := status == http.StatusOK
						if served == verdict.OK {
							continue
						}
						detail := fmt.Sprintf("CanServe OK=%v, handler %d", verdict.OK, status)
						if known {
							gapSeen[cell] = true
							t.Logf("%s: known gap %s with audio=%d only=%v: %s", cell, gap, a, only, detail)
							continue
						}
						t.Errorf("%s: DISAGREEMENT with audio=%d only=%v: %s; verdict tracks=%+v",
							cell, a, only, detail, verdict.Tracks)
					}
				}
				// Subtitle selection maps to t<N> (OnlySelected) or dt<N>
				// (default), exactly like audio. subs is empty for files with
				// no subtitle tracks, so those keep the audio-only matrix.
				//
				// A bare t<N> clears the A/V masks (task B1b), and an HLS
				// master with no variant is a 400 - a pre-existing grammar
				// property pinned in subtitle_serve_test.go. OnlySelected
				// therefore names the default A/V tracks too, so the
				// advertised URL is a normal A/V manifest carrying the
				// subtitle selection. A side-file WebVTT asset has no A/V
				// tracks (its URL stays un-tokened), so only its dt form is
				// exercised; the OnlySelected form is skipped.
				video, audioDefault := firstTrackNumber(info, TrackVideo), firstTrackNumber(info, TrackAudio)
				for _, only := range []bool{true, false} {
					if only && video == 0 && audioDefault == 0 {
						continue
					}
					for _, sub := range subs {
						tgt := target
						tgt.Subtitle = sub
						tgt.OnlySelected = only
						if only {
							tgt.Video, tgt.Audio = video, audioDefault
						}

						verdict, err := CanServe(info, tgt)
						if err != nil {
							t.Errorf("%s: CanServe(subtitle=%d only=%v): %v", cell, sub, only, err)
							continue
						}
						loc, err := Location(name, tgt)
						if err != nil {
							t.Errorf("%s: Location(subtitle=%d only=%v): %v", cell, sub, only, err)
							continue
						}
						status, _ := conformanceFetch(h, conformanceHost+"/"+loc)
						served := status == http.StatusOK
						if served == verdict.OK {
							continue
						}
						detail := fmt.Sprintf("CanServe OK=%v, handler %d", verdict.OK, status)
						if known {
							gapSeen[cell] = true
							t.Logf("%s: known gap %s with subtitle=%d only=%v: %s", cell, gap, sub, only, detail)
							continue
						}
						t.Errorf("%s: DISAGREEMENT with subtitle=%d only=%v: %s; verdict tracks=%+v",
							cell, sub, only, detail, verdict.Tracks)
					}
				}
			}
		})
	}

	for cell := range gapTested {
		if !gapSeen[cell] {
			t.Errorf("known gap %s appears fixed for every selection; remove it from conformanceGaps", cell)
		}
	}
}

// TestLocationTranscode pins the master URLs of the plan §5 table. The -q token
// follows the selection tokens, and audio is always -a<N>, never -da<N>.
func TestLocationTranscode(t *testing.T) {
	hlsTS := func(video, audio int, only bool, spec TranscodeSpec) Target {
		return Target{Protocol: ProtocolHLS, Packager: PackagerMPEGTS,
			Video: video, Audio: audio, OnlySelected: only, Transcode: &spec}
	}
	cases := []struct {
		name   string
		target Target
		want   string
	}{
		{
			"master v1 a2 720p 3 Mbps", hlsTS(1, 2, true, TranscodeSpec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3_000_000}),
			"hls/9f3a/master-v1-a2-qh720r3000.m3u8",
		},
		{
			"master v1 a2 720p 3 Mbps on hls+fmp4", Target{Protocol: ProtocolHLS, Packager: PackagerFMP4,
				Video: 1, Audio: 2, OnlySelected: true,
				Transcode: &TranscodeSpec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3_000_000}},
			"hlsfmp4/9f3a/master-v1-a2-qh720r3000.m3u8",
		},
		{
			"master v1 a2 720p 3 Mbps, not only selected: still -a2", hlsTS(1, 2, false, TranscodeSpec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3_000_000}),
			"hls/9f3a/master-v1-a2-qh720r3000.m3u8",
		},
		{
			"master v1 burn PGS 1 no audio", hlsTS(1, 0, true, TranscodeSpec{VideoCodec: "h264", MaxHeight: 1080, BurnSubtitle: 1}),
			"hls/9f3a/master-v1-qh1080r0b1.m3u8",
		},
		{
			"master v1 a2 t3 rendition selection (WebVTT subtitle)", Target{Protocol: ProtocolHLS, Packager: PackagerMPEGTS,
				Video: 1, Audio: 2, Subtitle: 3, OnlySelected: true,
				Transcode: &TranscodeSpec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3_000_000}},
			"hls/9f3a/master-v1-a2-t3-qh720r3000.m3u8",
		},
		{
			"default bitrate and no height cap is r0", hlsTS(1, 1, true, TranscodeSpec{VideoCodec: "h264"}),
			"hls/9f3a/master-v1-a1-qh0r0.m3u8",
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got, err := Location("9f3a", tc.target)
			if err != nil {
				t.Fatalf("Location: %v", err)
			}
			if got != tc.want {
				t.Errorf("Location = %q, want %q", got, tc.want)
			}
		})
	}
}

// TestLocationTranscodeTokens pins the other rows of the plan §5 table. Those
// names belong to the handler's artifacts (index, segment, rendition), so this
// checks only that the token in each row is the one Spec.Token gives for its
// spec: one spec, one spelling.
func TestLocationTranscodeTokens(t *testing.T) {
	rows := []struct {
		name  string
		spec  TranscodeSpec
		token string
	}{
		{"index, seg, rendition at 720p 3 Mbps", TranscodeSpec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3_000_000}, "qh720r3000"},
		{"master burn PGS 1 at 1080p, default bitrate", TranscodeSpec{VideoCodec: "h264", MaxHeight: 1080, BurnSubtitle: 1}, "qh1080r0b1"},
	}
	for _, row := range rows {
		if got := "-" + row.spec.toSpec().Token(); got != "-"+row.token {
			t.Errorf("%s: token = %q, want %q", row.name, got, "-"+row.token)
		}
	}
}

func TestLocationTranscodeErrors(t *testing.T) {
	ok := TranscodeSpec{VideoCodec: "h264", MaxHeight: 720}
	for _, tc := range []struct {
		name   string
		target Target
		is     error
	}{
		{"dash+fmp4 has no -q", Target{Protocol: ProtocolDASH, Packager: PackagerFMP4, Video: 1, Transcode: &ok}, ErrUnsupportedFormat},
		{"dash+webm has no -q", Target{Protocol: ProtocolDASH, Packager: PackagerWebM, Video: 1, Transcode: &ok}, ErrUnsupportedFormat},
		{"video 0 is an error", Target{Protocol: ProtocolHLS, Packager: PackagerMPEGTS, Transcode: &ok}, nil},
		{"odd max height", Target{Protocol: ProtocolHLS, Packager: PackagerMPEGTS, Video: 1,
			Transcode: &TranscodeSpec{VideoCodec: "h264", MaxHeight: 721}}, nil},
		{"bitrate not a multiple of 1000", Target{Protocol: ProtocolHLS, Packager: PackagerMPEGTS, Video: 1,
			Transcode: &TranscodeSpec{VideoCodec: "h264", MaxBitrateBPS: 3_000_500}}, nil},
		{"unknown video codec", Target{Protocol: ProtocolHLS, Packager: PackagerMPEGTS, Video: 1,
			Transcode: &TranscodeSpec{VideoCodec: "hevc"}}, nil},
	} {
		t.Run(tc.name, func(t *testing.T) {
			got, err := Location("9f3a", tc.target)
			if err == nil {
				t.Fatalf("Location = %q, want an error", got)
			}
			if tc.is != nil && !errors.Is(err, tc.is) {
				t.Errorf("error = %v, want %v", err, tc.is)
			}
		})
	}
}
