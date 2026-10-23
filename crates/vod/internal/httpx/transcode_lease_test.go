// Transcode opener lease (B6, plan §7.7): the run's source lease is the same
// one LoadAsset takes, held until the session releases it, so CloseWithTimeout
// waits for it and a replaced file keeps serving the version the run opened.
package httpx

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/kownip/vod/internal/source"
)

func TestTranscodeOpenerHoldsLease(t *testing.T) {
	engine, err := NewEngine(source.DirSource{Root: leaseCorpus(t)}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = engine.Close() })

	asset, relLoad, err := engine.loadAssetLease(context.Background(), "avc_aac.mp4")
	if err != nil {
		t.Fatal(err)
	}
	if got, want := AssetVersion(asset), asset.file.Version(); got != want || got == "" {
		t.Errorf("AssetVersion = %q, want the held File's version %q", got, want)
	}

	f, modTime, release, err := engine.TranscodeOpener("avc_aac.mp4")(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if f == nil {
		t.Fatal("opener returned no File")
	}
	if f.Size() != asset.FileSize {
		t.Errorf("opened File size = %d, want %d", f.Size(), asset.FileSize)
	}
	if !modTime.Equal(asset.ModTime) {
		t.Errorf("opened mod time = %v, want %v", modTime, asset.ModTime)
	}
	buf := make([]byte, 4)
	if _, err := f.ReadAt(buf, 0); err != nil {
		t.Errorf("ReadAt through the lease: %v", err)
	}

	// The request-scoped lease is released; only the run's lease remains, so a
	// close must wait for it.
	relLoad()
	err = engine.CloseWithTimeout(50 * time.Millisecond)
	if !errors.Is(err, ErrCloseTimeout) {
		t.Fatalf("CloseWithTimeout with a run lease held = %v, want ErrCloseTimeout", err)
	}

	release()
	if err := engine.CloseWithTimeout(10 * time.Second); err != nil {
		t.Fatalf("CloseWithTimeout after the run released its lease: %v", err)
	}
}

func TestTranscodeWindow(t *testing.T) {
	for _, tc := range []struct {
		name           string
		totalMS, segMS uint64
		k              uint32
		startMS, endMS uint64
		ok             bool
	}{
		{"first", 12000, 4000, 0, 0, 4000, true},
		{"last full", 12000, 4000, 2, 8000, 12000, true},
		{"past end", 12000, 4000, 3, 0, 0, false},
		{"short last", 10000, 4000, 2, 8000, 10000, true},
		{"zero total", 0, 4000, 0, 0, 0, false},
		{"zero segment", 12000, 0, 0, 0, 0, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			start, end, ok := TranscodeWindow(tc.totalMS, tc.segMS, tc.k)
			if start != tc.startMS || end != tc.endMS || ok != tc.ok {
				t.Errorf("TranscodeWindow(%d,%d,%d) = [%d,%d) ok=%v, want [%d,%d) ok=%v",
					tc.totalMS, tc.segMS, tc.k, start, end, ok, tc.startMS, tc.endMS, tc.ok)
			}
		})
	}
}
