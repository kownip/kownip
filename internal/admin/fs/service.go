// Package fs lets the admin surface pick a directory on the host. A request
// reads one directory and answers its subdirectories: no file names, sizes,
// contents or timestamps, and nothing is written.
package fs

import (
	"errors"
	"fmt"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"syscall"

	"github.com/kownip/moss/internal/platform/api"
)

// MaxEntries is the default cap on the entries of one listing.
const MaxEntries = 1000

// Entry is one subdirectory of a listed directory.
type Entry struct {
	Name string
	// Path is absolute and symlink-resolved: the value a client sends back as
	// root_path.
	Path string
}

// Listing is the directory a request asked for.
type Listing struct {
	// Path is cleaned and symlink-resolved.
	Path string
	// Parent is nil at /.
	Parent  *string
	Entries []Entry
	// Truncated is true when a listable entry exists beyond the cap. The
	// listing is one snapshot, and the total is not counted.
	Truncated bool
}

// Service reads directories. limit is the entry cap; NewService takes it so a
// test can use a small one.
type Service struct {
	limit int
}

// NewService returns a Service that lists at most limit entries.
func NewService(limit int) *Service {
	return &Service{limit: limit}
}

// List answers the directory at p. p must be absolute and free of NUL bytes.
// Symlinks and .. are resolved before anything is read, so the answer always
// names the directory moss would scan. Errors are *api.Error values.
func (s *Service) List(p string) (Listing, error) {
	if strings.ContainsRune(p, 0) {
		return Listing{}, api.BadRequest("invalid_path", "path contains a NUL byte")
	}
	if !filepath.IsAbs(p) {
		return Listing{}, api.BadRequest("invalid_path", "path must be absolute")
	}
	// Not cleaned first: a lexical .. after a symlink would name the wrong
	// directory. EvalSymlinks resolves .. against the real parent.
	resolved, err := filepath.EvalSymlinks(p)
	if err != nil {
		return Listing{}, pathError(p, err)
	}
	info, err := os.Stat(resolved)
	if err != nil {
		return Listing{}, pathError(p, err)
	}
	if !info.IsDir() {
		return Listing{}, api.BadRequest("not_a_directory", "%s is not a directory", resolved)
	}
	dirents, err := os.ReadDir(resolved)
	if err != nil {
		return Listing{}, pathError(p, err)
	}

	listing := Listing{Path: resolved, Parent: parentOf(resolved), Entries: []Entry{}}
	// ReadDir returns names sorted, so the listing is sorted too.
	for _, d := range dirents {
		entry, ok := entryOf(resolved, d)
		if !ok {
			continue
		}
		if len(listing.Entries) == s.limit {
			listing.Truncated = true
			break
		}
		listing.Entries = append(listing.Entries, entry)
	}
	return listing, nil
}

// entryOf reports whether d is a directory, or a symlink that resolves to one,
// and names it. Broken links and links to files are skipped.
func entryOf(dir string, d os.DirEntry) (Entry, bool) {
	p := filepath.Join(dir, d.Name())
	if d.Type()&os.ModeSymlink != 0 {
		target, err := filepath.EvalSymlinks(p)
		if err != nil {
			return Entry{}, false
		}
		info, err := os.Stat(target)
		if err != nil || !info.IsDir() {
			return Entry{}, false
		}
		return Entry{Name: d.Name(), Path: target}, true
	}
	if !d.IsDir() {
		return Entry{}, false
	}
	return Entry{Name: d.Name(), Path: p}, true
}

// parentOf returns the parent of a resolved path, or nil at /.
func parentOf(resolved string) *string {
	if resolved == string(filepath.Separator) {
		return nil
	}
	parent := filepath.Dir(resolved)
	return &parent
}

// pathError maps a filesystem error on p to the API error for it. Anything
// else is internal: the detail goes to the log, not the client.
func pathError(p string, err error) error {
	switch {
	case errors.Is(err, os.ErrNotExist):
		return api.Errorf(http.StatusNotFound, "path_not_found", "no such directory: %s", p)
	case errors.Is(err, os.ErrPermission):
		return api.Errorf(http.StatusForbidden, "permission_denied", "permission denied: %s", p)
	case errors.Is(err, syscall.ENOTDIR):
		return api.BadRequest("not_a_directory", "%s is not a directory", p)
	}
	return fmt.Errorf("fs: list %s: %w", p, err)
}
