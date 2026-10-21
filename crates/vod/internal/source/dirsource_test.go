package source_test

import (
	"bytes"
	"context"
	"errors"
	"io"
	"os"
	"path/filepath"
	"sync"
	"testing"
	"time"

	"github.com/kownip/vod/internal/source"
)

func writeTestFile(t *testing.T, dir, name string, data []byte) string {
	t.Helper()
	path := filepath.Join(dir, name)
	if err := os.WriteFile(path, data, 0o644); err != nil {
		t.Fatal(err)
	}
	return path
}

func openTestFile(t *testing.T, d source.DirSource, id string) source.File {
	t.Helper()
	f, err := d.Open(context.Background(), id)
	if err != nil {
		t.Fatalf("Open(%q): %v", id, err)
	}
	t.Cleanup(func() { _ = f.Close() })
	return f
}

func TestDirSourceOpen(t *testing.T) {
	dir := t.TempDir()
	want := []byte("hello from dirsource")
	path := writeTestFile(t, dir, "movie.mp4", want)

	f := openTestFile(t, source.DirSource{Root: dir}, "movie.mp4")

	fi, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}
	if f.Size() != fi.Size() {
		t.Errorf("Size = %d, want %d", f.Size(), fi.Size())
	}
	if !f.ModTime().Equal(fi.ModTime()) {
		t.Errorf("ModTime = %v, want %v", f.ModTime(), fi.ModTime())
	}
	if f.Version() == "" {
		t.Error("Version is empty")
	}

	got := make([]byte, len(want))
	if _, err := f.ReadAt(got, 0); err != nil {
		t.Fatalf("ReadAt: %v", err)
	}
	if !bytes.Equal(got, want) {
		t.Errorf("ReadAt = %q, want %q", got, want)
	}
}

func TestDirSourceNotFound(t *testing.T) {
	dir := t.TempDir()
	writeTestFile(t, dir, "movie.mp4", []byte("data"))
	if err := os.Mkdir(filepath.Join(dir, "sub"), 0o755); err != nil {
		t.Fatal(err)
	}

	ids := []string{
		"",
		".",
		"..",
		"../x",
		"a/b",
		"/abs",
		`a\b`,
		"....//....//etc/passwd",
		"..\\..\\x",
		"movie\x00.mp4",
		"missing.mp4",
		"sub", // a directory, not a regular file
	}
	for _, id := range ids {
		t.Run(id, func(t *testing.T) {
			f, err := (source.DirSource{Root: dir}).Open(context.Background(), id)
			if err == nil {
				if f != nil {
					_ = f.Close()
				}
				t.Fatalf("Open(%q) succeeded, want ErrNotFound", id)
			}
			if !errors.Is(err, source.ErrNotFound) {
				t.Fatalf("Open(%q) error = %v, want ErrNotFound", id, err)
			}
		})
	}
}

func TestDirSourceVersion(t *testing.T) {
	dir := t.TempDir()
	path := writeTestFile(t, dir, "movie.mp4", []byte("abcdefgh"))

	t1 := time.Now().Add(-2 * time.Hour).Truncate(time.Second)
	if err := os.Chtimes(path, t1, t1); err != nil {
		t.Fatal(err)
	}
	d := source.DirSource{Root: dir}
	v1 := openTestFile(t, d, "movie.mp4").Version()
	v1again := openTestFile(t, d, "movie.mp4").Version()
	if v1 != v1again {
		t.Errorf("Version of unchanged file changed: %q != %q", v1, v1again)
	}

	// Same size, different bytes and mtime: the version must change.
	if err := os.WriteFile(path, []byte("ABCDEFGH"), 0o644); err != nil {
		t.Fatal(err)
	}
	t2 := t1.Add(time.Hour)
	if err := os.Chtimes(path, t2, t2); err != nil {
		t.Fatal(err)
	}
	v2 := openTestFile(t, d, "movie.mp4").Version()
	if v2 == v1 {
		t.Errorf("Version after rewrite = %q, want a different value", v1)
	}
}

func TestDirFileReadAt(t *testing.T) {
	dir := t.TempDir()
	writeTestFile(t, dir, "movie.mp4", []byte("0123456789"))
	f := openTestFile(t, source.DirSource{Root: dir}, "movie.mp4")

	buf := make([]byte, 4)
	n, err := f.ReadAt(buf, 3)
	if err != nil || n != 4 || string(buf) != "3456" {
		t.Fatalf("ReadAt(4, 3) = %d, %v, %q; want 4, nil, %q", n, err, buf, "3456")
	}

	n, err = f.ReadAt(buf, 8)
	if !errors.Is(err, io.EOF) {
		t.Fatalf("short ReadAt at EOF error = %v, want io.EOF", err)
	}
	if n != 2 || string(buf[:n]) != "89" {
		t.Fatalf("short ReadAt = %d, %q; want 2, %q", n, buf[:n], "89")
	}

	n, err = f.ReadAt(buf, 20)
	if !errors.Is(err, io.EOF) || n != 0 {
		t.Fatalf("ReadAt past EOF = %d, %v; want 0, io.EOF", n, err)
	}
}

func TestDirFileConcurrentReadAt(t *testing.T) {
	dir := t.TempDir()
	data := make([]byte, 64*1024)
	for i := range data {
		data[i] = byte(i * 31)
	}
	writeTestFile(t, dir, "movie.mp4", data)
	f := openTestFile(t, source.DirSource{Root: dir}, "movie.mp4")

	const (
		goroutines = 16
		readsEach  = 200
		readSize   = 256
	)
	var wg sync.WaitGroup
	errs := make(chan error, goroutines)
	for g := 0; g < goroutines; g++ {
		wg.Add(1)
		go func(g int) {
			defer wg.Done()
			buf := make([]byte, readSize)
			for i := 0; i < readsEach; i++ {
				off := int64((g*101 + i*7919) % (len(data) - readSize))
				n, err := f.ReadAt(buf, off)
				if err != nil {
					errs <- err
					return
				}
				if n != readSize || !bytes.Equal(buf, data[off:off+readSize]) {
					errs <- errors.New("concurrent ReadAt returned wrong bytes")
					return
				}
			}
		}(g)
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		t.Fatal(err)
	}
}

func TestDirFileCloseTwice(t *testing.T) {
	dir := t.TempDir()
	writeTestFile(t, dir, "movie.mp4", []byte("data"))
	f, err := (source.DirSource{Root: dir}).Open(context.Background(), "movie.mp4")
	if err != nil {
		t.Fatal(err)
	}
	if err := f.Close(); err != nil {
		t.Fatalf("first Close: %v", err)
	}
	_ = f.Close() // must not panic
}

// IDs that name a real, readable file must still be refused when the file is
// not directly under Root. The ids in TestDirSourceNotFound name nothing that
// exists, so they would also fail on a plain os.Open.
func TestDirSourceRefusesExistingFilesOutsideRootFlatNamespace(t *testing.T) {
	parent := t.TempDir()
	root := filepath.Join(parent, "root")
	if err := os.MkdirAll(filepath.Join(root, "sub"), 0o755); err != nil {
		t.Fatal(err)
	}
	writeTestFile(t, root, "movie.mp4", []byte("data"))
	writeTestFile(t, filepath.Join(root, "sub"), "inner.mp4", []byte("nested"))
	writeTestFile(t, parent, "outside.mp4", []byte("secret"))

	for _, id := range []string{
		"sub/inner.mp4",    // nested file that exists
		"../outside.mp4",   // file outside Root that exists
		"./movie.mp4",      // not a clean name, though it resolves to a served file
		"movie.mp4/",       // trailing separator
		"sub/../movie.mp4", // dot-dot that resolves inside Root
		"sub//inner.mp4",
	} {
		f, err := (source.DirSource{Root: root}).Open(context.Background(), id)
		if err == nil {
			_ = f.Close()
			t.Errorf("Open(%q) succeeded, want ErrNotFound", id)
			continue
		}
		if !errors.Is(err, source.ErrNotFound) {
			t.Errorf("Open(%q) error = %v, want ErrNotFound", id, err)
		}
	}
	// The one valid name still opens, so the refusals above are not a broken Root.
	openTestFile(t, source.DirSource{Root: root}, "movie.mp4")
}
