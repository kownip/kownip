// J2 corpus invariant: no fragment served as fMP4 may carry a traf without
// samples (a tfhd+tfdt-only traf, or a zero-sample trun). See
// internal/mp4/empty_traf_test.go for the unit-level pin and the player
// symptom: hls.js rejects such a tail fragment and doubles the duration.
package httpx

import (
	"context"
	"fmt"
	"testing"
)

func TestFragmentNoEmptyTraf(t *testing.T) {
	e, names := g10Corpus(t)
	// Muxed fMP4 (HLS) and single-track fMP4 (DASH). /hls/ is omitted: its
	// container is selected by the server, and the corpus AVC files serve TS
	// there, not fragments.
	patterns := []string{
		"/hlsfmp4/%s/seg-%%d-v1-a1.m4s",
		"/dash/%s/fragment-%%d-v1.m4s",
		"/dash/%s/fragment-%%d-a1.m4s",
	}
	segments, tails, muxedTracks := 0, 0, 0
	for _, name := range names {
		asset, err := e.LoadAsset(context.Background(), name)
		if err != nil {
			t.Logf("%s: not loadable (%v)", name, err)
			continue
		}
		for _, pattern := range patterns {
			tmpl := fmt.Sprintf(pattern, name)
			route, err := ParseRoute(fmt.Sprintf(tmpl, 1))
			if err != nil {
				t.Fatalf("%s: %v", name, err)
			}
			tracks, err := e.ServeTracks(route, asset)
			if err != nil {
				continue // this selection has no such track in this file
			}
			for seg := 1; seg <= 64; seg++ {
				route, err := ParseRoute(fmt.Sprintf(tmpl, seg))
				if err != nil {
					t.Fatalf("%s %s: %v", name, tmpl, err)
				}
				body, _, err := e.FragmentBody(route, asset)
				if err != nil {
					if StatusCode(err) == 404 {
						break
					}
					t.Fatalf("%s %s seg %d: %v", name, tmpl, seg, err)
				}
				trafs := parseFragmentTrafs(t, body)
				if len(trafs) == 0 {
					t.Errorf("%s %s seg %d: fragment has no traf", name, tmpl, seg)
				}
				for _, tr := range trafs {
					if tr.samples == 0 {
						t.Errorf("%s %s seg %d: traf for track %d has no samples (a tfdt-only or zero-sample traf makes hls.js reject the fragment)",
							name, tmpl, seg, tr.track)
					}
				}
				if len(tracks) > 1 {
					muxedTracks++
					if len(trafs) == 1 {
						tails++
					}
				}
				segments++
			}
		}
	}
	if segments == 0 {
		t.Fatal("no fMP4 fragments were checked")
	}
	if muxedTracks == 0 {
		t.Fatal("no muxed fragment was checked")
	}
	if tails == 0 {
		t.Fatal("vacuous: no muxed fragment had a track with no samples, so the empty-traf case was not exercised")
	}
	t.Logf("checked %d fragments; %d muxed fragments carried a single traf", segments, tails)
}
