// Stage 5b conformance: for every corpus file, every valid (protocol,
// packager) target and every audio selection, the URL Location builds must
// answer 200 exactly when CanServe says the Target is OK.
//
// The known G-gap cells from capabilities_conformance_test.go are excluded
// from the equivalence (stage 5 already asserts them once); here they are
// only checked for "still disagreeing", so fixing the handler forces the
// entry's removal rather than silently changing the meaning of this test.
package vod

import (
	"context"
	"fmt"
	"io"
	"log"
	"net/http"
	"os"
	"path/filepath"
	"testing"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/httpx/server"
	"github.com/kownip/vod/internal/source"
)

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
	h := server.New(engine, log.New(io.Discard, "", 0)).Mux()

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
