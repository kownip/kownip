package httpx

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"testing"

	"github.com/kownip/vod/internal/source"
)

type cancelProbeSource struct {
	source.Source
	cancel context.CancelFunc
	reads  int
}
type cancelProbeFile struct {
	source.File
	parent *cancelProbeSource
}

func (s *cancelProbeSource) Open(ctx context.Context, id string) (source.File, error) {
	f, err := s.Source.Open(ctx, id)
	if err != nil {
		return nil, err
	}
	return &cancelProbeFile{File: f, parent: s}, nil
}
func (f *cancelProbeFile) ReadAt(p []byte, off int64) (int, error) {
	f.parent.reads++
	n, err := f.File.ReadAt(p, off)
	f.parent.cancel()
	return n, err
}
func TestProbeStopsReadingWhenCanceled(t *testing.T) {
	root := filepath.Join("..", "..", "tests", "corpus", "files")
	if _, err := os.Stat(filepath.Join(root, "avc_aac.mkv")); os.IsNotExist(err) {
		t.Skip("media corpus not installed")
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	src := &cancelProbeSource{Source: source.DirSource{Root: root}, cancel: cancel}
	engine, err := NewEngine(src, 4000)
	if err != nil {
		t.Fatal(err)
	}
	_, _, _, err = engine.ProbeAssetExtra(ctx, "avc_aac.mkv")
	if !errors.Is(err, context.Canceled) {
		t.Fatalf("probe error = %v, want context.Canceled", err)
	}
	if src.reads != 1 {
		t.Fatalf("source reads = %d after cancellation, want 1", src.reads)
	}
}
