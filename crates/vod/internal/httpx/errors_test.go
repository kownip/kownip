// Part C (stage 6): the request pipeline's errors match the public sentinels
// with errors.Is through the real failure paths, while status codes and
// messages stay exactly as the reference classifies them.
package httpx

import (
	"context"
	"errors"
	"net/http"
	"os"
	"path/filepath"
	"testing"

	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/verr"
)

func errorsEngine(t *testing.T) (*Engine, string) {
	t.Helper()
	corpus, err := filepath.Abs("../../tests/corpus/files")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(corpus, "avc_aac.mp4")); err != nil {
		t.Skipf("test corpus not built (%v)", err)
	}
	e, err := NewEngine(source.DirSource{Root: corpus}, 4000)
	if err != nil {
		t.Fatalf("NewEngine: %v", err)
	}
	return e, corpus
}

func TestTypedErrorsOnRealPaths(t *testing.T) {
	engine, corpus := errorsEngine(t)

	t.Run("missing id is ErrNotFound", func(t *testing.T) {
		_, err := engine.LoadAsset(context.Background(), "does-not-exist.mp4")
		if err == nil {
			t.Fatal("LoadAsset succeeded for a missing id")
		}
		if got := StatusCode(err); got != http.StatusNotFound {
			t.Errorf("status = %d, want 404", got)
		}
		if !errors.Is(err, source.ErrNotFound) {
			t.Errorf("errors.Is(err, source.ErrNotFound) = false: %v", err)
		}
	})

	t.Run("nocues mkv loads (backlog G6)", func(t *testing.T) {
		asset, err := engine.LoadAsset(context.Background(), "avc_aac_nocues.mkv")
		if err != nil {
			t.Fatalf("LoadAsset(avc_aac_nocues.mkv): %v (pipe-written MKVs are supported since G6)", err)
		}
		if len(asset.Tracks) != 2 || asset.DurationMillis == 0 {
			t.Errorf("asset = %d tracks, %d ms", len(asset.Tracks), asset.DurationMillis)
		}
	})

	t.Run("truncated nocues mkv is a 404", func(t *testing.T) {
		dir := t.TempDir()
		data, err := os.ReadFile(filepath.Join(corpus, "avc_aac_nocues.mkv"))
		if err != nil {
			t.Skipf("corpus missing: %v", err)
		}
		if err := os.WriteFile(filepath.Join(dir, "short.mkv"), data[:200], 0o600); err != nil {
			t.Fatal(err)
		}
		e, err := NewEngine(source.DirSource{Root: dir}, 4000)
		if err != nil {
			t.Fatalf("NewEngine: %v", err)
		}
		_, err = e.LoadAsset(context.Background(), "short.mkv")
		if err == nil {
			t.Fatal("LoadAsset accepted a truncated MKV")
		}
		if got := StatusCode(err); got != http.StatusNotFound {
			t.Errorf("status = %d, want 404 (%v)", got, err)
		}
		if !errors.Is(err, source.ErrNotFound) {
			t.Errorf("errors.Is(err, source.ErrNotFound) = false: %v", err)
		}
	})

	t.Run("vp9 over hls is ErrUnsupportedCodec", func(t *testing.T) {
		route, err := ParseRoute("/hls/vp9_opus.mp4/index.m3u8")
		if err != nil {
			t.Fatalf("ParseRoute: %v", err)
		}
		asset, err := engine.LoadAsset(context.Background(), route.ID)
		if err != nil {
			t.Fatalf("LoadAsset: %v", err)
		}
		_, err = engine.ServeTracks(route, asset)
		if err == nil {
			t.Fatal("ServeTracks accepted VP9/Opus over HLS")
		}
		if got := StatusCode(err); got != http.StatusBadRequest {
			t.Errorf("status = %d, want 400 (manifest class)", got)
		}
		if !errors.Is(err, verr.ErrUnsupportedCodec) {
			t.Errorf("errors.Is(err, ErrUnsupportedCodec) = false: %v", err)
		}
		if err.Error() != "no matching streams were found" {
			t.Errorf("message = %q, want the reference's", err.Error())
		}
	})

	t.Run("vp9 segment is a 404-class ErrUnsupportedCodec", func(t *testing.T) {
		route, err := ParseRoute("/hls/vp9_opus.mp4/seg-1-v1-a1.ts")
		if err != nil {
			t.Fatalf("ParseRoute: %v", err)
		}
		asset, err := engine.LoadAsset(context.Background(), route.ID)
		if err != nil {
			t.Fatalf("LoadAsset: %v", err)
		}
		_, err = engine.ServeTracks(route, asset)
		if err == nil {
			t.Fatal("ServeTracks accepted VP9/Opus over HLS")
		}
		if got := StatusCode(err); got != http.StatusNotFound {
			t.Errorf("status = %d, want 404 (segment class)", got)
		}
		if !errors.Is(err, verr.ErrUnsupportedCodec) {
			t.Errorf("errors.Is(err, ErrUnsupportedCodec) = false: %v", err)
		}
	})

	t.Run("unknown container is ErrUnsupportedFormat", func(t *testing.T) {
		dir := t.TempDir()
		junk := append([]byte{0x00, 0x01, 0x02, 0x03}, []byte("not a container")...)
		if err := os.WriteFile(filepath.Join(dir, "junk.bin"), junk, 0o600); err != nil {
			t.Fatal(err)
		}
		e, err := NewEngine(source.DirSource{Root: dir}, 4000)
		if err != nil {
			t.Fatalf("NewEngine: %v", err)
		}
		_, err = e.LoadAsset(context.Background(), "junk.bin")
		if err == nil {
			t.Fatal("LoadAsset accepted an unknown container")
		}
		if got := StatusCode(err); got != http.StatusNotFound {
			t.Errorf("status = %d, want 404", got)
		}
		if !errors.Is(err, verr.ErrUnsupportedFormat) {
			t.Errorf("errors.Is(err, ErrUnsupportedFormat) = false: %v", err)
		}
		if err.Error() != "failed to identify the file format" {
			t.Errorf("message = %q, want the reference's", err.Error())
		}
	})

	_ = corpus
}
