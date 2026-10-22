package vod_test

// Stage 8 item 1: vod.New returns the public *Engine, and every method in
// docs/api.md §2 exists and answers from the same code the handler uses.

import (
	"context"
	"errors"
	"net/http"
	"os"
	"path/filepath"
	"reflect"
	"sync"
	"testing"

	"github.com/kownip/vod"
)

func newEngine(t *testing.T, opts vod.Options) *vod.Engine {
	t.Helper()
	e, err := vod.New(opts)
	if err != nil {
		t.Fatalf("vod.New: %v", err)
	}
	// A request built with httptest.NewRequest carries context.Background,
	// so its cache lease is never released; Close is exercised by its own
	// tests with an explicit short CloseTimeout.
	return e
}

func TestEngineFromNew(t *testing.T) {
	e := newEngine(t, vod.Options{Root: snapshotCorpusDir(t)})

	var h http.Handler = e.Handler()
	rec := get(t, h, "/hls/avc_aac.mp4/master.m3u8")
	if rec.Code != http.StatusOK {
		t.Fatalf("Handler: status = %d, want 200", rec.Code)
	}

	caps := e.Capabilities()
	if !reflect.DeepEqual(caps, vod.CapabilityMatrix()) {
		t.Errorf("Engine.Capabilities() differs from vod.CapabilityMatrix()")
	}
	if caps.Version == 0 || len(caps.Entries) == 0 {
		t.Fatalf("Capabilities is empty: %+v", caps)
	}
}

// TestEngineProbeAndDecisions pins the probe values the media server consumes
// and that the decision helpers agree with the package-level functions.
func TestEngineProbeAndDecisions(t *testing.T) {
	e := newEngine(t, vod.Options{Root: snapshotCorpusDir(t)})

	info, err := e.Probe(context.Background(), "avc_aac_2audio.mp4")
	if err != nil {
		t.Fatalf("Probe: %v", err)
	}
	if info.ID != "avc_aac_2audio.mp4" || info.Container != "mp4" || info.DurationMS != 12021 {
		t.Errorf("Probe summary = %+v", info)
	}
	if len(info.Tracks) != 3 {
		t.Fatalf("tracks = %d, want 3 (video + 2 audio)", len(info.Tracks))
	}
	if info.Tracks[0].Type != vod.TrackVideo || info.Tracks[0].CodecName != "h264" ||
		info.Tracks[0].Video == nil || info.Tracks[0].Video.Width != 640 {
		t.Errorf("video track = %+v", info.Tracks[0])
	}
	if info.Tracks[2].Type != vod.TrackAudio || info.Tracks[2].Number != 2 ||
		info.Tracks[2].Language != "deu" || info.Tracks[2].Default {
		t.Errorf("second audio track = %+v", info.Tracks[2])
	}

	// CanServe and Location are the package-level answers.
	tgt := vod.Target{Protocol: vod.ProtocolHLS, Packager: vod.PackagerMPEGTS, Audio: 2}
	wantVerdict, wantErr := vod.CanServe(info, tgt)
	gotVerdict, gotErr := e.CanServe(info, tgt)
	if !reflect.DeepEqual(gotVerdict, wantVerdict) || (gotErr == nil) != (wantErr == nil) {
		t.Errorf("Engine.CanServe = (%+v, %v), want (%+v, %v)", gotVerdict, gotErr, wantVerdict, wantErr)
	}
	wantLoc, wantErr := vod.Location("avc_aac_2audio.mp4", tgt)
	gotLoc, gotErr := e.Location("avc_aac_2audio.mp4", tgt)
	if gotLoc != wantLoc || (gotErr == nil) != (wantErr == nil) {
		t.Errorf("Engine.Location = (%q, %v), want (%q, %v)", gotLoc, gotErr, wantLoc, wantErr)
	}
	if _, err := e.Location("id", vod.Target{Protocol: "rtmp"}); err == nil {
		t.Error("Location accepted an unsupported target")
	}
}

// TestEngineProbeErrors checks that Probe errors match the public sentinels.
func TestEngineProbeErrors(t *testing.T) {
	e := newEngine(t, vod.Options{Root: snapshotCorpusDir(t)})

	_, err := e.Probe(context.Background(), "does-not-exist.mp4")
	if !errors.Is(err, vod.ErrNotFound) {
		t.Errorf("missing item: errors.Is(ErrNotFound) = false: %v", err)
	}

	_, err = e.Probe(context.Background(), "avc_aac_nocues.mkv")
	if !errors.Is(err, vod.ErrNotFound) || !errors.Is(err, vod.ErrUnsupportedFormat) {
		t.Errorf("nocues MKV: errors.Is(ErrNotFound/ErrUnsupportedFormat) = false: %v", err)
	}
}

// TestEngineProbeFiresNoHook is the stage-4 contract at the public boundary:
// Probe never goes through the serving cache, so it reports no load event.
func TestEngineProbeFiresNoHook(t *testing.T) {
	var mu sync.Mutex
	loads := 0
	e := newEngine(t, vod.Options{
		Root: snapshotCorpusDir(t),
		Hooks: vod.Hooks{OnLoad: func(vod.LoadEvent) {
			mu.Lock()
			loads++
			mu.Unlock()
		}},
	})

	for i := 0; i < 3; i++ {
		if _, err := e.Probe(context.Background(), "avc_aac.mp4"); err != nil {
			t.Fatalf("Probe: %v", err)
		}
	}
	mu.Lock()
	defer mu.Unlock()
	if loads != 0 {
		t.Errorf("Probe fired %d OnLoad event(s), want 0", loads)
	}
}

// TestEngineInvalidateReloads keeps the stage-3 semantics at the new API: any
// ID works (no extension or UUID validation), and Invalidate forces the next
// request to reparse (observable as a new OnLoad event).
func TestEngineInvalidateReloads(t *testing.T) {
	root := t.TempDir()
	src, err := filepath.Abs(filepath.Join("tests", "corpus", "files", "avc_aac.mp4"))
	if err != nil {
		t.Fatal(err)
	}
	if err := copyEngineFixture(src, filepath.Join(root, "01hx8z6q")); err != nil {
		t.Fatal(err)
	}

	var mu sync.Mutex
	loads := 0
	e := newEngine(t, vod.Options{
		Root: root,
		Hooks: vod.Hooks{OnLoad: func(vod.LoadEvent) {
			mu.Lock()
			loads++
			mu.Unlock()
		}},
	})

	h := e.Handler()
	if rec := get(t, h, "/hls/01hx8z6q/master.m3u8"); rec.Code != http.StatusOK {
		t.Fatalf("opaque id: status = %d, want 200", rec.Code)
	}
	get(t, h, "/hls/01hx8z6q/master.m3u8") // warm, no second load
	mu.Lock()
	before := loads
	mu.Unlock()
	if before != 1 {
		t.Fatalf("load events after cold + warm = %d, want 1", before)
	}

	e.Invalidate("01hx8z6q")
	if rec := get(t, h, "/hls/01hx8z6q/master.m3u8"); rec.Code != http.StatusOK {
		t.Fatalf("after Invalidate: status = %d, want 200", rec.Code)
	}
	mu.Lock()
	defer mu.Unlock()
	if loads != before+1 {
		t.Errorf("load events after Invalidate = %d, want %d", loads, before+1)
	}
}

// copyEngineFixture copies a corpus file to path.
func copyEngineFixture(from, to string) error {
	data, err := os.ReadFile(from)
	if err != nil {
		return err
	}
	return os.WriteFile(to, data, 0o600)
}
