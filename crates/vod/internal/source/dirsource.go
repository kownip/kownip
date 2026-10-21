package source

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"
)

// DirSource serves files directly under Root. The ID is a plain file name:
// empty, ".", "..", path separators, NUL and anything that escapes Root are
// rejected. Only regular files are served.
type DirSource struct {
	Root string
}

// Open implements Source. Every failure to produce an open regular file is
// reported as ErrNotFound, so callers never see filesystem error details.
func (d DirSource) Open(_ context.Context, id string) (File, error) {
	if !validID(id) {
		return nil, fmt.Errorf("%w: bad id %q", ErrNotFound, id)
	}
	path := filepath.Join(d.Root, id)
	// defense in depth: validID already rejects separators, but the joined
	// path must still resolve directly under Root.
	rel, err := filepath.Rel(d.Root, path)
	if err != nil || rel == ".." || strings.HasPrefix(rel, ".."+string(filepath.Separator)) {
		return nil, fmt.Errorf("%w: bad id %q", ErrNotFound, id)
	}
	f, err := os.Open(path)
	if err != nil {
		return nil, fmt.Errorf("%w: %q", ErrNotFound, id)
	}
	fi, err := f.Stat()
	if err != nil {
		_ = f.Close()
		return nil, fmt.Errorf("%w: %q", ErrNotFound, id)
	}
	if !fi.Mode().IsRegular() {
		_ = f.Close()
		return nil, fmt.Errorf("%w: %q", ErrNotFound, id)
	}
	return &dirFile{
		File:    f,
		size:    fi.Size(),
		modTime: fi.ModTime(),
		version: fileVersion(fi),
	}, nil
}

// validID keeps an ID to one file name on every platform. Backslashes are
// rejected even on unix so a Windows deployment cannot turn an ID into a path.
func validID(id string) bool {
	if id == "" || id == "." || id == ".." {
		return false
	}
	if strings.ContainsRune(id, 0) {
		return false
	}
	if strings.ContainsAny(id, `/\`) {
		return false
	}
	if filepath.IsAbs(id) || filepath.VolumeName(id) != "" {
		return false
	}
	return filepath.Clean(id) == id
}

// dirFile is an *os.File plus the metadata captured at open time. Size and
// ModTime stay those of the opened file even if the path is later replaced.
type dirFile struct {
	*os.File
	size    int64
	modTime time.Time
	version string
}

func (f *dirFile) Size() int64        { return f.size }
func (f *dirFile) ModTime() time.Time { return f.modTime }
func (f *dirFile) Version() string    { return f.version }
