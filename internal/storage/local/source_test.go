package local

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/kownip/moss/internal/vodengine"
)

type fakeLocator map[string][2]string // id -> {root, relPath}

func (l fakeLocator) Locate(_ context.Context, id string) (string, string, error) {
	loc, ok := l[id]
	if !ok {
		return "", "", vodengine.ErrNotFound
	}
	return loc[0], loc[1], nil
}

func write(t *testing.T, path, content string) {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
}

func TestOpen(t *testing.T) {
	root := t.TempDir()
	outside := t.TempDir()
	write(t, filepath.Join(root, "Movies", "Dune.mkv"), "0123456789")
	write(t, filepath.Join(outside, "secret.mkv"), "secret")
	if err := os.Mkdir(filepath.Join(root, "dir"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(filepath.Join(outside, "secret.mkv"), filepath.Join(root, "linked.mkv")); err != nil {
		t.Skipf("symlinks unavailable: %v", err)
	}

	src := New(fakeLocator{
		"ok":        {root, filepath.Join("Movies", "Dune.mkv")},
		"missing":   {root, "nope.mkv"},
		"directory": {root, "dir"},
		"dotdot":    {root, filepath.Join("..", filepath.Base(outside), "secret.mkv")},
		"absolute":  {root, filepath.Join(outside, "secret.mkv")},
		"symlink":   {root, "linked.mkv"},
	})

	tests := []struct {
		id       string
		notFound bool
	}{
		{"ok", false},
		{"symlink", false},
		{"unknown id", true},
		{"missing", true},
		{"directory", true},
		{"dotdot", true},
		{"absolute", true},
	}
	for _, tc := range tests {
		t.Run(tc.id, func(t *testing.T) {
			f, err := src.Open(context.Background(), tc.id)
			if tc.notFound {
				if !errors.Is(err, vodengine.ErrNotFound) {
					t.Fatalf("err = %v, want ErrNotFound", err)
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			defer f.Close()
			if f.Version() == "" {
				t.Error("empty Version")
			}
		})
	}
}

func TestFileContents(t *testing.T) {
	root := t.TempDir()
	write(t, filepath.Join(root, "a.mkv"), "0123456789")
	f, err := New(fakeLocator{"a": {root, "a.mkv"}}).Open(context.Background(), "a")
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()

	if f.Size() != 10 {
		t.Errorf("Size = %d, want 10", f.Size())
	}
	if time.Since(f.ModTime()) > time.Minute {
		t.Errorf("ModTime = %v, want recent", f.ModTime())
	}
	buf := make([]byte, 4)
	if n, err := f.ReadAt(buf, 3); err != nil || string(buf[:n]) != "3456" {
		t.Errorf("ReadAt = %q, %v; want 3456", buf[:n], err)
	}
	// The contract requires an error on a short read.
	if n, err := f.ReadAt(make([]byte, 4), 8); err == nil || n != 2 {
		t.Errorf("short ReadAt = %d, %v; want 2 and an error", n, err)
	}
}

func TestVersion(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "a.mkv")
	write(t, path, "aaaa")
	src := New(fakeLocator{"a": {root, "a.mkv"}})
	version := func() string {
		t.Helper()
		f, err := src.Open(context.Background(), "a")
		if err != nil {
			t.Fatal(err)
		}
		defer f.Close()
		return f.Version()
	}

	first := version()
	if again := version(); again != first {
		t.Errorf("Version changed without a write: %q then %q", first, again)
	}

	// Same size, later mtime.
	later := time.Now().Add(time.Hour)
	if err := os.Chtimes(path, later, later); err != nil {
		t.Fatal(err)
	}
	touched := version()
	if touched == first {
		t.Error("Version did not change when only mtime changed")
	}

	// Different size.
	write(t, path, "aaaaaaaa")
	if grown := version(); grown == touched {
		t.Error("Version did not change when the size changed")
	}
}
