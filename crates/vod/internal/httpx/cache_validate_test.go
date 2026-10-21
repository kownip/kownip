package httpx

import (
	"bytes"
	"context"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/kownip/vod/internal/source"
)

// Stage 3 retired PLAN.md D5 (cache validation as an opt-in). TestCacheValidationOptIn
// pinned the OLD contract and is replaced by the tests below:
//
//   - its "validation OFF keeps serving stale metadata" assertion becomes
//     TestCacheStaleWithinWindow: that staleness now exists only inside the
//     configured revalidation window, not forever;
//   - its "validation ON reparses after a replacement" assertion becomes
//     TestCacheFreshAfterWindow and TestCacheFreshAfterInvalidate: the re-check
//     is always on and happens after the window or immediately on Invalidate;
//   - its "an mtime-only change reparses" assertion becomes
//     TestCacheMTimeChangeReparses, driven by File.Version instead of size+mtime
//     equality, with revalidation on every request;
//   - its implicit claim that the asset carries no bytes is replaced by a direct
//     "the metadata and the bytes come from the same handle" assertion in
//     TestCacheFreshAfterInvalidate.
//
// Together they assert the new contract: stale only within the window, fresh
// after the window or Invalidate, and never old metadata over new bytes.

// cacheFixturePair returns two corpus files of different lengths and writes the
// first at dir/media.mp4.
func cacheFixturePair(t *testing.T, dir string) (path string, first, second []byte) {
	t.Helper()
	corpus := "../../tests/corpus/files"
	var err error
	first, err = os.ReadFile(filepath.Join(corpus, "tiny_3s.mp4"))
	if err != nil {
		t.Fatalf("corpus: %v", err)
	}
	second, err = os.ReadFile(filepath.Join(corpus, "avc_ac3.mp4"))
	if err != nil {
		t.Fatalf("corpus: %v", err)
	}
	if len(first) == len(second) {
		t.Fatalf("fixtures must differ in size for these tests (%d bytes each)", len(first))
	}
	path = filepath.Join(dir, "media.mp4")
	if err := os.WriteFile(path, first, 0o644); err != nil {
		t.Fatal(err)
	}
	return path, first, second
}

// cacheReplace publishes data at path with an atomic rename and a fresh mtime,
// the way an operator replaces a file.
func cacheReplace(t *testing.T, path string, data []byte) {
	t.Helper()
	tmp := path + ".tmp"
	if err := os.WriteFile(tmp, data, 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.Rename(tmp, path); err != nil {
		t.Fatal(err)
	}
	later := time.Now().Add(2 * time.Second)
	if err := os.Chtimes(path, later, later); err != nil {
		t.Fatal(err)
	}
}

// TestCacheStaleWithinWindow: inside the revalidation window a cached entry is
// served without opening the source at all, so a replacement is invisible
// until the window expires. (Replaces the old "validation OFF" assertion; the
// staleness is now bounded by RevalidateAfter instead of lasting forever.)
func TestCacheStaleWithinWindow(t *testing.T) {
	dir := t.TempDir()
	path, first, second := cacheFixturePair(t, dir)

	engine, err := NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	engine.SetRevalidateAfter(time.Hour)

	a1, rel1, err := engine.loadAssetLease(context.Background(), "media.mp4")
	if err != nil {
		t.Fatalf("first load: %v", err)
	}
	defer rel1()
	if a1.FileSize != int64(len(first)) {
		t.Fatalf("first load file size %d, want %d", a1.FileSize, len(first))
	}

	cacheReplace(t, path, second)

	a2, rel2, err := engine.loadAssetLease(context.Background(), "media.mp4")
	if err != nil {
		t.Fatalf("second load: %v", err)
	}
	defer rel2()
	if a2 != a1 {
		t.Fatalf("inside the window a cached entry must be served without a reparse; got a new asset")
	}
	if a2.FileSize != int64(len(first)) {
		t.Fatalf("inside the window file size %d, want the STALE %d (staleness is bounded, not forbidden)", a2.FileSize, len(first))
	}

	// The held handle still reads the OLD inode: metadata and bytes agree.
	got := make([]byte, 8)
	if _, err := a2.file.ReadAt(got, 0); err != nil {
		t.Fatalf("read through the held File: %v", err)
	}
	if !bytes.Equal(got, first[:8]) {
		t.Fatalf("held handle serves %x, want the old file's %x: metadata and bytes must come from one handle", got, first[:8])
	}
}

// TestCacheFreshAfterWindow: once the entry is older than RevalidateAfter, one
// version check notices the replacement and reparses. (Replaces the old
// "validation ON reparses" assertion.)
func TestCacheFreshAfterWindow(t *testing.T) {
	dir := t.TempDir()
	path, first, second := cacheFixturePair(t, dir)

	engine, err := NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	engine.SetRevalidateAfter(20 * time.Millisecond)

	a1, rel1, err := engine.loadAssetLease(context.Background(), "media.mp4")
	if err != nil {
		t.Fatalf("first load: %v", err)
	}
	rel1()
	if a1.FileSize != int64(len(first)) {
		t.Fatalf("first load file size %d, want %d", a1.FileSize, len(first))
	}

	cacheReplace(t, path, second)
	time.Sleep(50 * time.Millisecond)

	a2, rel2, err := engine.loadAssetLease(context.Background(), "media.mp4")
	if err != nil {
		t.Fatalf("second load: %v", err)
	}
	defer rel2()
	if a2 == a1 {
		t.Fatalf("after the window the replaced file must be reparsed")
	}
	if a2.FileSize != int64(len(second)) {
		t.Fatalf("after the window file size %d, want the NEW %d", a2.FileSize, len(second))
	}
}

// TestCacheFreshAfterInvalidate: Invalidate drops the entry immediately, and
// the next load parses from a NEW handle whose bytes and metadata match.
// (Replaces the old opt-in reparse assertion for the explicit path, and adds
// the "never a hybrid" check the old test could not make.)
func TestCacheFreshAfterInvalidate(t *testing.T) {
	dir := t.TempDir()
	path, first, second := cacheFixturePair(t, dir)

	engine, err := NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	engine.SetRevalidateAfter(time.Hour)

	a1, rel1, err := engine.loadAssetLease(context.Background(), "media.mp4")
	if err != nil {
		t.Fatalf("first load: %v", err)
	}
	rel1()
	if a1.FileSize != int64(len(first)) {
		t.Fatalf("first load file size %d, want %d", a1.FileSize, len(first))
	}

	cacheReplace(t, path, second)
	engine.Invalidate("media.mp4")

	a2, rel2, err := engine.loadAssetLease(context.Background(), "media.mp4")
	if err != nil {
		t.Fatalf("load after invalidate: %v", err)
	}
	defer rel2()
	if a2 == a1 {
		t.Fatalf("Invalidate did not drop the cached asset")
	}
	// The parsed metadata and the sample handle must describe the SAME bytes.
	if a2.FileSize != int64(len(second)) {
		t.Fatalf("after invalidate file size %d, want the NEW %d", a2.FileSize, len(second))
	}
	got := make([]byte, 8)
	if _, err := a2.file.ReadAt(got, 0); err != nil {
		t.Fatalf("read through the new handle: %v", err)
	}
	if !bytes.Equal(got, second[:8]) {
		t.Fatalf("new handle serves %x, want the new file's %x: metadata and bytes must come from one handle", got, second[:8])
	}
}

// TestCacheMTimeChangeReparses: a same-size file whose mtime moved is a
// different Version, so a per-request check reparses it. (Replaces the old
// "size+mtime validator notices a touch" assertion.)
func TestCacheMTimeChangeReparses(t *testing.T) {
	dir := t.TempDir()
	path, first, _ := cacheFixturePair(t, dir)

	engine, err := NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	engine.SetRevalidateAfter(-1)

	a1, rel1, err := engine.loadAssetLease(context.Background(), "media.mp4")
	if err != nil {
		t.Fatalf("first load: %v", err)
	}
	rel1()
	if a1.FileSize != int64(len(first)) {
		t.Fatalf("first load file size %d, want %d", a1.FileSize, len(first))
	}

	later := time.Now().Add(5 * time.Second)
	if err := os.Chtimes(path, later, later); err != nil {
		t.Fatal(err)
	}

	a2, rel2, err := engine.loadAssetLease(context.Background(), "media.mp4")
	if err != nil {
		t.Fatalf("load after touch: %v", err)
	}
	defer rel2()
	if a2 == a1 {
		t.Fatalf("a changed Version (mtime/inode) must reparse even when the size is unchanged")
	}
}
