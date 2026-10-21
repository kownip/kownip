package httpx

import (
	"context"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/kownip/vod/internal/source"
)

// TestCacheValidationOptIn pins PLAN.md D5 as decided: the metadata cache is
// path-keyed with NO validation by default, exactly like the reference, so a
// file replaced under a running server keeps serving the OLD parsed metadata.
// -cache-validate (Engine.SetCacheValidation) is the opt-in safety net.
//
// Both directions are asserted, because either one alone would be a misleading
// test: with validation off the staleness must be observable (that is the
// reference behaviour the byte-identical gates measure), and with it on the
// reparse must happen. The real-world incident this encodes: a byte-identical
// replacement of hevc_aac.mp4 left two reference containers serving metadata
// for the previous bytes, and every timing matched - only stcS differed.
func TestCacheValidationOptIn(t *testing.T) {
	dir := t.TempDir()
	corpus := "../../tests/corpus/files"
	first, err := os.ReadFile(filepath.Join(corpus, "tiny_3s.mp4"))
	if err != nil {
		t.Fatalf("corpus: %v", err)
	}
	second, err := os.ReadFile(filepath.Join(corpus, "avc_ac3.mp4"))
	if err != nil {
		t.Fatalf("corpus: %v", err)
	}
	if len(first) == len(second) {
		t.Fatalf("fixtures must differ in size for this test to be meaningful (%d bytes each)", len(first))
	}
	path := filepath.Join(dir, "media.mp4")
	if err := os.WriteFile(path, first, 0o644); err != nil {
		t.Fatal(err)
	}

	engine, err := NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}

	a1, err := engine.LoadAsset(context.Background(), "media.mp4")
	if err != nil {
		t.Fatalf("first load: %v", err)
	}
	// C1: MP4 assets retain no Data; the validator compares FileSize.
	if a1.FileSize != int64(len(first)) {
		t.Fatalf("first load file size %d, want %d", a1.FileSize, len(first))
	}

	// Replace the file with different content, as an operator would.
	if err := os.WriteFile(path, second, 0o644); err != nil {
		t.Fatal(err)
	}
	later := time.Now().Add(2 * time.Second)
	if err := os.Chtimes(path, later, later); err != nil {
		t.Fatal(err)
	}

	// Default: faithful to the reference. The replacement is invisible.
	a2, err := engine.LoadAsset(context.Background(), "media.mp4")
	if err != nil {
		t.Fatalf("second load: %v", err)
	}
	if a2 != a1 {
		t.Fatalf("validation OFF must return the cached asset; got a new parse - the " +
			"faithful default changed and the byte-identical gates no longer measure the reference")
	}
	if len(a2.Data) != 0 && len(a2.Data) != len(first) {
		t.Fatalf("validation OFF returned %d bytes, want the STALE %d (this is the reference's "+
			"documented staleness, PLAN.md D5)", len(a2.Data), len(first))
	}
	if a2.FileSize != int64(len(first)) {
		t.Fatalf("validation OFF file size %d, want the STALE %d (this is the reference's "+
			"documented staleness, PLAN.md D5)", a2.FileSize, len(first))
	}

	// Opt in: the same call must now notice and reparse.
	engine.SetCacheValidation(true)
	a3, err := engine.LoadAsset(context.Background(), "media.mp4")
	if err != nil {
		t.Fatalf("load with validation: %v", err)
	}
	if a3 == a1 {
		t.Fatalf("-cache-validate did not reparse after the file changed")
	}
	// C1: MP4 assets retain no Data; the validator compares FileSize.
	if a3.FileSize != int64(len(second)) {
		t.Fatalf("-cache-validate file size %d, want the NEW %d", a3.FileSize, len(second))
	}

	// A same-size, mtime-only change must also reparse: compare by identity,
	// since reparsing identical bytes yields identical tracks.
	if err := os.Chtimes(path, later.Add(5*time.Second), later.Add(5*time.Second)); err != nil {
		t.Fatal(err)
	}
	a4, err := engine.LoadAsset(context.Background(), "media.mp4")
	if err != nil {
		t.Fatalf("load after touched mtime: %v", err)
	}
	if a4 == a3 {
		t.Fatalf("-cache-validate ignored an mtime change with an unchanged size")
	}
}
