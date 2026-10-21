//go:build unix

package source_test

import (
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/kownip/vod/internal/source"
)

// A file replaced by another with the same size and the same mtime is the
// case the inode exists for.
func TestDirSourceVersionSeesReplacementWithSameSizeAndMtime(t *testing.T) {
	dir := t.TempDir()
	path := writeTestFile(t, dir, "movie.mp4", []byte("aaaaaaaa"))
	mt := time.Now().Add(-time.Hour).Truncate(time.Second)
	if err := os.Chtimes(path, mt, mt); err != nil {
		t.Fatal(err)
	}
	d := source.DirSource{Root: dir}
	v1 := openTestFile(t, d, "movie.mp4").Version()

	repl := writeTestFile(t, dir, "replacement.tmp", []byte("bbbbbbbb"))
	if err := os.Chtimes(repl, mt, mt); err != nil {
		t.Fatal(err)
	}
	if err := os.Rename(repl, filepath.Join(dir, "movie.mp4")); err != nil {
		t.Fatal(err)
	}
	v2 := openTestFile(t, d, "movie.mp4").Version()
	if v1 == v2 {
		t.Errorf("Version unchanged (%q) after a same-size, same-mtime replacement", v1)
	}
}
